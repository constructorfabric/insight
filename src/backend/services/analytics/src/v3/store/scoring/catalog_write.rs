use sea_orm::{ConnectionTrait, DbBackend, Statement};

use super::StoreError;
use super::changes::{CatalogChanges, RowChanges, RuleChange};
use super::maria::failed;
use crate::v3::domain::access::TenantId;
use crate::v3::domain::scoring::roles::{MainRoleRule, PersonRole, RoleKind, RoleSource};
use crate::v3::store::bound;
use crate::v3::store::scoring_catalog::{Catalog, RoleRecord, builtin_formulas, builtin_roles};

const ASSIGNMENTS_PER_INSERT: usize = 500;

const BUILTIN_CREATED_BY: &str = "00000000-0000-0000-0000-000000000000";
const BUILTIN_CREATED_AT: &str = "2026-01-01 00:00:00.000000";

pub(super) async fn write_changes(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
    changes: &CatalogChanges<'_>,
) -> Result<(), StoreError> {
    write_roles(conn, tenant, &changes.roles).await?;
    write_assignments(conn, tenant, &changes.assignments).await?;
    if let Some(rule) = &changes.rule {
        write_rule(conn, tenant, rule).await?;
    }
    Ok(())
}

// INVARIANT: the rule goes last; a tenant that holds it is seeded, so a deleted built-in stays deleted.
// SAFETY: runs in autocommit; inside the locking transaction INSERT IGNORE deadlocks on the upgrade.
pub(super) async fn seed_builtins(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
) -> Result<(), StoreError> {
    let roles = builtin_roles();
    let marks = vec!["({tenant}, ?, ?, ?)"; roles.len()].join(", ");
    execute(
        conn,
        tenant,
        &format!(
            "INSERT IGNORE INTO scoring_role (insight_tenant_id, id, name, formula_id) VALUES {marks}"
        ),
        roles.into_iter().flat_map(|role| {
            [
                role.id.to_string().into(),
                role.name.into(),
                role.formula_id.map(|id| id.to_string()).into(),
            ]
        }),
    )
    .await?;

    let formulas = builtin_formulas();
    let marks = vec!["({tenant}, ?, ?, 1, ?, ?, ?)"; formulas.len()].join(", ");
    let mut values: Vec<sea_orm::Value> = Vec::new();
    for (role_id, formula_id, document) in formulas {
        let document = serde_json::to_string(&document).map_err(|error| {
            tracing::error!(%error, "a built-in formula could not be encoded");
            StoreError::Failed
        })?;
        values.extend([
            formula_id.to_string().into(),
            role_id.to_string().into(),
            document.into(),
            BUILTIN_CREATED_BY.into(),
            BUILTIN_CREATED_AT.into(),
        ]);
    }
    execute(
        conn,
        tenant,
        &format!(
            "INSERT IGNORE INTO scoring_formula_version
                (insight_tenant_id, id, role_id, version, document, created_by, created_at)
             VALUES {marks}"
        ),
        values,
    )
    .await?;

    let rule = Catalog::default().rule;
    let cases = serde_json::to_string(&case_json(&rule)).map_err(failed)?;
    execute(
        conn,
        tenant,
        "INSERT IGNORE INTO scoring_main_role_rule
            (insight_tenant_id, id, source, field_name, cases, default_role_id)
         VALUES ({tenant}, ?, ?, ?, ?, ?)",
        [
            rule.id.to_string().into(),
            rule.source.into(),
            rule.field.into(),
            cases.into(),
            rule.default_role_id.map(|id| id.to_string()).into(),
        ],
    )
    .await
}

async fn execute(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
    sql: &str,
    values: impl IntoIterator<Item = sea_orm::Value>,
) -> Result<(), StoreError> {
    conn.execute_raw(bound(
        tenant,
        Statement::from_sql_and_values(DbBackend::MySql, sql, values),
    ))
    .await
    .map_err(failed)?;
    Ok(())
}

async fn write_roles(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
    roles: &RowChanges<'_, RoleRecord>,
) -> Result<(), StoreError> {
    for id in &roles.removed {
        execute(
            conn,
            tenant,
            "DELETE FROM scoring_role WHERE insight_tenant_id = {tenant} AND id = ?",
            [id.to_string().into()],
        )
        .await?;
    }
    for role in &roles.changed {
        execute(
            conn,
            tenant,
            "UPDATE scoring_role SET name = ?, formula_id = ?
             WHERE insight_tenant_id = {tenant} AND id = ?",
            [
                role.name.clone().into(),
                role.formula_id.map(|id| id.to_string()).into(),
                role.id.to_string().into(),
            ],
        )
        .await?;
    }
    for role in &roles.added {
        execute(
            conn,
            tenant,
            "INSERT INTO scoring_role (insight_tenant_id, id, name, formula_id)
             VALUES ({tenant}, ?, ?, ?)",
            [
                role.id.to_string().into(),
                role.name.clone().into(),
                role.formula_id.map(|id| id.to_string()).into(),
            ],
        )
        .await?;
    }
    Ok(())
}

async fn write_assignments(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
    rows: &RowChanges<'_, PersonRole>,
) -> Result<(), StoreError> {
    for id in &rows.removed {
        execute(
            conn,
            tenant,
            "DELETE FROM scoring_person_role WHERE insight_tenant_id = {tenant} AND id = ?",
            [id.to_string().into()],
        )
        .await?;
    }
    for row in &rows.changed {
        let mut values = assignment_values(row);
        values.rotate_left(1);
        execute(
            conn,
            tenant,
            "UPDATE scoring_person_role
             SET person_id = ?, role_id = ?, kind = ?, source = ?, valid_from = ?, valid_to = ?
             WHERE insight_tenant_id = {tenant} AND id = ?",
            values,
        )
        .await?;
    }
    for batch in rows.added.chunks(ASSIGNMENTS_PER_INSERT) {
        let placeholders = vec!["({tenant}, ?, ?, ?, ?, ?, ?, ?)"; batch.len()].join(", ");
        execute(
            conn,
            tenant,
            &format!(
                "INSERT INTO scoring_person_role
                    (insight_tenant_id, id, person_id, role_id, kind, source, valid_from, valid_to)
                 VALUES {placeholders}"
            ),
            batch.iter().flat_map(|row| assignment_values(row)),
        )
        .await?;
    }
    Ok(())
}

fn assignment_values(row: &PersonRole) -> [sea_orm::Value; 7] {
    [
        row.id.to_string().into(),
        row.person_id.clone().into(),
        row.role_id.map(|id| id.to_string()).into(),
        kind_name(row.kind).into(),
        source_name(row.source).into(),
        row.valid_from.map(|date| date.to_string()).into(),
        row.valid_to.map(|date| date.to_string()).into(),
    ]
}

async fn write_rule(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
    change: &RuleChange<'_>,
) -> Result<(), StoreError> {
    let rule = change.rule;
    let cases = serde_json::to_string(&case_json(rule)).map_err(|error| {
        tracing::error!(%error, "the main role rule could not be encoded");
        StoreError::Failed
    })?;

    execute(
        conn,
        tenant,
        "UPDATE scoring_main_role_rule
         SET source = ?, field_name = ?, cases = ?, default_role_id = ?
         WHERE insight_tenant_id = {tenant} AND id = ?",
        [
            rule.source.clone().into(),
            rule.field.clone().into(),
            cases.into(),
            rule.default_role_id.map(|id| id.to_string()).into(),
            change.stored_id.to_string().into(),
        ],
    )
    .await
}

fn case_json(rule: &MainRoleRule) -> Vec<serde_json::Value> {
    rule.cases
        .iter()
        .map(|case| {
            serde_json::json!({
                "regex": case.regex,
                "role_id": case.role_id.to_string(),
            })
        })
        .collect()
}

fn kind_name(kind: RoleKind) -> &'static str {
    match kind {
        RoleKind::Main => "main",
        RoleKind::Additional => "additional",
    }
}

fn source_name(source: RoleSource) -> &'static str {
    match source {
        RoleSource::Admin => "admin",
        RoleSource::Rule => "rule",
        RoleSource::Default => "default",
    }
}
