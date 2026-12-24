use std::time::Duration;

use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, DbErr, Statement};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::lock_retry::{RetryPolicy, retry_on_lock_conflict};
use super::persons_repo::{LoginBinding, resolve_login_binding};
use super::resolution_repo::{is_lock_conflict, mysql_error_number};
use super::roles_repo::has_active_role;
use super::sql_named::bind_named;
use super::tenant_scope::tenant_of;
use crate::domain::built_in_role::BuiltInRole;
use crate::domain::seed::Author;
use crate::domain::tenant_admin_seed::{TENANT_ADMIN_SEED_REASON, TenantAdmin};

const MYSQL_ER_AUTOINC_READ_FAILED: u16 = 1467;

const INSERT_RETRY: RetryPolicy = RetryPolicy {
    attempts: 3,
    backoff: Duration::from_millis(200),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seeded {
    pub person_id: Uuid,
    pub bound_by: Author,
    pub binding_written: bool,
    pub admin: SeededRole,
    pub owner: Option<SeededRole>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeededRole {
    Granted,
    AlreadyActive,
    Revoked,
}

#[derive(Debug, thiserror::Error)]
pub enum SeedError {
    #[error("the account is decided as not-a-person in this tenant; no admin to seed")]
    DecidedNotAPerson,
    #[error(transparent)]
    Db(#[from] anyhow::Error),
}

pub async fn seed_admin(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    admin: &TenantAdmin,
    now: sea_orm::prelude::DateTime,
) -> Result<Seeded, SeedError> {
    let binding_written = retry_on_lock_conflict(
        "tenant admin seed binding",
        &INSERT_RETRY,
        is_insert_conflict,
        || bind_if_unbound_in_tenant(db, ctx, admin, now),
    )
    .await?;

    let LoginBinding {
        person_id,
        author: bound_by,
    } = resolve_login_binding(db, ctx, &admin.source_type, &admin.external_id)
        .await?
        .ok_or(SeedError::DecidedNotAPerson)?;

    let admin_role = seed_role(db, ctx, person_id, BuiltInRole::Admin).await?;
    let owner_role = if admin.owner {
        Some(seed_role(db, ctx, person_id, BuiltInRole::Owner).await?)
    } else {
        None
    };

    Ok(Seeded {
        person_id,
        bound_by,
        binding_written,
        admin: admin_role,
        owner: owner_role,
    })
}

async fn seed_role(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    person_id: Uuid,
    role: BuiltInRole,
) -> anyhow::Result<SeededRole> {
    let granted = retry_on_lock_conflict(
        "tenant admin seed role",
        &INSERT_RETRY,
        is_insert_conflict,
        || grant_if_never_held(db, ctx, person_id, role),
    )
    .await?;

    Ok(if granted {
        SeededRole::Granted
    } else if has_active_role(db, ctx, person_id, role.id()).await? {
        SeededRole::AlreadyActive
    } else {
        SeededRole::Revoked
    })
}

// WORKAROUND: InnoDB reports a deadlock on the auto-increment lock of an INSERT ... SELECT as 1467.
fn is_insert_conflict(error: &DbErr) -> bool {
    is_lock_conflict(error) || mysql_error_number(error) == Some(MYSQL_ER_AUTOINC_READ_FAILED)
}

/// MariaDB refuses a bare subquery on the INSERT's own target; the inner derived
/// table is what makes the self-reference legal.
async fn bind_if_unbound_in_tenant(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    admin: &TenantAdmin,
    now: sea_orm::prelude::DateTime,
) -> anyhow::Result<bool> {
    const SQL: &str = r"
        INSERT INTO persons
            (value_type, insight_source_type, insight_source_id, insight_tenant_id,
             value_id, value_full_text, value, person_id, author_person_id, reason,
             created_at)
        SELECT * FROM (
            SELECT 'id' AS c1, @source_type AS c2, @source_id AS c3, @tenant_id AS c4,
                   @account_id AS c5, NULL AS c6, NULL AS c7, @person_id AS c8,
                   @author_person_id AS c9, @reason AS c10, @created_at AS c11
        ) AS incoming
        WHERE NOT EXISTS (
            SELECT 1 FROM (
                SELECT 1 FROM persons
                WHERE insight_tenant_id = @tenant_id
                  AND value_type = 'id'
                  AND insight_source_type = @source_type
                  AND value_id = @account_id
                LIMIT 1
            ) AS decided
        )
    ";

    let tenant_id = tenant_of(ctx)?;
    let row = admin.binding(now);
    let (sql, values) = bind_named(
        SQL,
        &[
            ("source_type", row.account.source_type.as_str().into()),
            (
                "source_id",
                row.account.source_id.as_bytes().to_vec().into(),
            ),
            ("tenant_id", tenant_id.as_bytes().to_vec().into()),
            ("account_id", row.account.account_id.as_str().into()),
            ("person_id", row.person_id.as_bytes().to_vec().into()),
            (
                "author_person_id",
                row.author_person_id.as_bytes().to_vec().into(),
            ),
            ("reason", row.reason.as_str().into()),
            ("created_at", row.created_at.into()),
        ],
    )?;

    let result = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            &sql,
            values,
        ))
        .await?;
    Ok(result.rows_affected() > 0)
}

// INVARIANT: an ended row counts, so a revoke made in the UI survives the next upgrade.
// INVARIANT: only a person with an active admin row gets another built-in role.
async fn grant_if_never_held(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    person_id: Uuid,
    role: BuiltInRole,
) -> anyhow::Result<bool> {
    const SQL: &str = r"
        INSERT INTO person_roles
            (person_role_id, insight_tenant_id, person_id, role_id,
             valid_from, valid_to, author_person_id, reason)
        SELECT @person_role_id, @tenant_id, @person_id, @role_id,
               UTC_TIMESTAMP(6), NULL, @author_person_id, @reason
        WHERE NOT EXISTS (
            SELECT 1 FROM person_roles
            WHERE insight_tenant_id = @tenant_id
              AND person_id         = @person_id
              AND role_id           = @role_id
        )
        AND (@role_id = @admin_role_id OR EXISTS (
            SELECT 1 FROM person_roles
            WHERE insight_tenant_id = @tenant_id
              AND person_id         = @person_id
              AND role_id           = @admin_role_id
              AND valid_to IS NULL
        ))
    ";

    let tenant_id = tenant_of(ctx)?;
    let (sql, values) = bind_named(
        SQL,
        &[
            ("person_role_id", Uuid::now_v7().as_bytes().to_vec().into()),
            ("tenant_id", tenant_id.as_bytes().to_vec().into()),
            ("person_id", person_id.as_bytes().to_vec().into()),
            ("role_id", role.id().as_bytes().to_vec().into()),
            (
                "admin_role_id",
                BuiltInRole::Admin.id().as_bytes().to_vec().into(),
            ),
            ("author_person_id", Uuid::nil().as_bytes().to_vec().into()),
            ("reason", TENANT_ADMIN_SEED_REASON.into()),
        ],
    )?;

    let result = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            &sql,
            values,
        ))
        .await?;
    Ok(result.rows_affected() > 0)
}
