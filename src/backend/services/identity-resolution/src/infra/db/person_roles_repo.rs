use sea_orm::prelude::DateTime;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, IsolationLevel, Statement,
    TransactionTrait, Value,
};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::sql_named::bind_named;
use super::tenant_scope::{Tenant, tenant_of};
use crate::domain::built_in_role::{
    Assignment, BuiltInRole, Refusal, check_owner_grant, check_revoke,
};

const COLUMNS: &str = "person_role_id, insight_tenant_id, person_id, role_id, \
     valid_from, valid_to, author_person_id, reason, created_at";

#[expect(clippy::struct_field_names)] // columns are ids by nature (`*_id`)
#[derive(Debug, Clone)]
pub struct PersonRole {
    pub person_role_id: Uuid,
    pub insight_tenant_id: Uuid,
    pub person_id: Uuid,
    pub role_id: Uuid,
    pub valid_from: DateTime,
    pub valid_to: Option<DateTime>,
    pub author_person_id: Uuid,
    pub reason: Option<String>,
    pub created_at: DateTime,
}

fn id(r: &sea_orm::QueryResult, col: &str) -> anyhow::Result<Uuid> {
    let bytes: Vec<u8> = r.try_get("", col)?;
    Ok(Uuid::from_slice(&bytes)?)
}

fn bytes(id: Uuid) -> Value {
    id.as_bytes().to_vec().into()
}

fn row_to_person_role(r: &sea_orm::QueryResult) -> anyhow::Result<PersonRole> {
    Ok(PersonRole {
        person_role_id: id(r, "person_role_id")?,
        insight_tenant_id: id(r, "insight_tenant_id")?,
        person_id: id(r, "person_id")?,
        role_id: id(r, "role_id")?,
        valid_from: r.try_get("", "valid_from")?,
        valid_to: r.try_get("", "valid_to")?,
        author_person_id: id(r, "author_person_id")?,
        reason: r.try_get("", "reason")?,
        created_at: r.try_get("", "created_at")?,
    })
}

pub async fn get_by_id(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    person_role_id: Uuid,
) -> anyhow::Result<Option<PersonRole>> {
    let tenant_id = tenant_of(ctx)?;
    let sql = format!(
        "SELECT {COLUMNS} FROM person_roles \
         WHERE insight_tenant_id = ? AND person_role_id = ? LIMIT 1"
    );
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        &sql,
        [
            tenant_id.as_bytes().to_vec().into(),
            person_role_id.as_bytes().to_vec().into(),
        ],
    );
    db.query_one_raw(stmt)
        .await?
        .as_ref()
        .map(row_to_person_role)
        .transpose()
}

pub async fn list(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    filter_person: Option<Uuid>,
    filter_role: Option<Uuid>,
    active_only: bool,
    limit: u64,
) -> anyhow::Result<Vec<PersonRole>> {
    let tenant_id = tenant_of(ctx)?;
    let mut sql = format!("SELECT {COLUMNS} FROM person_roles WHERE insight_tenant_id = ?");
    let mut params: Vec<Value> = vec![tenant_id.as_bytes().to_vec().into()];
    if let Some(p) = filter_person {
        sql.push_str(" AND person_id = ?");
        params.push(p.as_bytes().to_vec().into());
    }
    if let Some(r) = filter_role {
        sql.push_str(" AND role_id = ?");
        params.push(r.as_bytes().to_vec().into());
    }
    if active_only {
        sql.push_str(" AND valid_to IS NULL");
    }
    sql.push_str(" ORDER BY created_at DESC, person_role_id DESC LIMIT ?");
    params.push(limit.into());

    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            &sql,
            params,
        ))
        .await?;
    rows.iter().map(row_to_person_role).collect()
}

#[derive(Debug, Clone, Copy)]
enum Read {
    Snapshot,
    ForUpdate,
}

pub async fn built_in_assignments(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
) -> anyhow::Result<Vec<Assignment>> {
    read_built_in_assignments(db, tenant_of(ctx)?, Read::Snapshot).await
}

async fn read_built_in_assignments(
    db: &impl ConnectionTrait,
    tenant_id: Tenant,
    read: Read,
) -> anyhow::Result<Vec<Assignment>> {
    const SQL: &str = r"
        SELECT person_role_id, person_id, role_id
        FROM person_roles
        WHERE insight_tenant_id = @tenant_id
          AND role_id IN (@admin_role_id, @owner_role_id)
          AND valid_to IS NULL
    ";

    let lock = match read {
        Read::Snapshot => "",
        Read::ForUpdate => " FOR UPDATE",
    };
    let (sql, values) = bind_named(
        &format!("{SQL}{lock}"),
        &[
            ("tenant_id", tenant_id.into()),
            ("admin_role_id", bytes(BuiltInRole::Admin.id())),
            ("owner_role_id", bytes(BuiltInRole::Owner.id())),
        ],
    )?;
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            &sql,
            values,
        ))
        .await?;

    let mut in_force = Vec::with_capacity(rows.len());
    for row in &rows {
        if let Some(role) = BuiltInRole::parse(id(row, "role_id")?) {
            in_force.push(Assignment {
                person_role_id: id(row, "person_role_id")?,
                person_id: id(row, "person_id")?,
                role,
            });
        }
    }
    Ok(in_force)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    Granted,
    UnknownRole,
    Refused(Refusal),
}

#[expect(clippy::too_many_arguments)] // mirrors the columns of one assignment row
pub async fn insert(
    db: &DatabaseConnection,
    person_role_id: Uuid,
    ctx: &SecurityContext,
    person_id: Uuid,
    role_id: Uuid,
    valid_from: Option<DateTime>,
    author_person_id: Uuid,
    reason: Option<&str>,
) -> anyhow::Result<Grant> {
    const SQL: &str = r"
        INSERT INTO person_roles
            (person_role_id, insight_tenant_id, person_id, role_id,
             valid_from, valid_to, author_person_id, reason)
        SELECT ?, ?, ?, r.role_id, IFNULL(?, UTC_TIMESTAMP(6)), NULL, ?, ?
        FROM roles r
        WHERE r.role_id = ?
          AND (r.insight_tenant_id IS NULL OR r.insight_tenant_id = ?)
    ";

    let tenant_id = tenant_of(ctx)?;
    let txn = begin(db).await?;
    match BuiltInRole::parse(role_id) {
        Some(BuiltInRole::Owner) => {
            let now = chrono::Utc::now().naive_utc();
            let in_force = read_built_in_assignments(&txn, tenant_id, Read::ForUpdate).await?;
            if let Err(refusal) =
                check_owner_grant(person_id, author_person_id, valid_from, now, &in_force)
            {
                return Ok(Grant::Refused(refusal));
            }
        }
        Some(BuiltInRole::Admin) | None => {}
    }

    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [
            person_role_id.as_bytes().to_vec().into(),
            tenant_id.as_bytes().to_vec().into(),
            person_id.as_bytes().to_vec().into(),
            valid_from.into(),
            author_person_id.as_bytes().to_vec().into(),
            reason.into(),
            role_id.as_bytes().to_vec().into(),
            tenant_id.into(),
        ],
    );
    let inserted = txn.execute_raw(stmt).await?.rows_affected();
    txn.commit().await?;
    Ok(if inserted == 0 {
        Grant::UnknownRole
    } else {
        Grant::Granted
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revoke {
    Revoked,
    NotInForce,
    Refused(Refusal),
}

pub async fn revoke(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    person_role_id: Uuid,
    author_person_id: Uuid,
    reason: Option<&str>,
) -> anyhow::Result<Revoke> {
    let txn = begin(db).await?;
    let in_force = read_built_in_assignments(&txn, tenant_of(ctx)?, Read::ForUpdate).await?;
    let built_in = in_force.iter().find(|a| a.person_role_id == person_role_id);
    if let Some(assignment) = built_in
        && let Err(refusal) = check_revoke(assignment, author_person_id, &in_force)
    {
        return Ok(Revoke::Refused(refusal));
    }

    let revoked = soft_delete(&txn, ctx, person_role_id, reason).await?;
    txn.commit().await?;
    Ok(if revoked == 0 {
        Revoke::NotInForce
    } else {
        Revoke::Revoked
    })
}

async fn begin(db: &DatabaseConnection) -> anyhow::Result<DatabaseTransaction> {
    Ok(db
        .begin_with_config(Some(IsolationLevel::RepeatableRead), None)
        .await?)
}

pub(crate) async fn soft_delete(
    db: &impl ConnectionTrait,
    ctx: &SecurityContext,
    person_role_id: Uuid,
    reason: Option<&str>,
) -> anyhow::Result<u64> {
    const SQL: &str = r"
        UPDATE person_roles
        SET valid_to = UTC_TIMESTAMP(6),
            reason   = COALESCE(?, reason)
        WHERE insight_tenant_id = ?
          AND person_role_id    = ?
          AND valid_to IS NULL
    ";

    let tenant_id = tenant_of(ctx)?;
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [
            reason.into(),
            tenant_id.as_bytes().to_vec().into(),
            person_role_id.as_bytes().to_vec().into(),
        ],
    );
    Ok(db.execute_raw(stmt).await?.rows_affected())
}
