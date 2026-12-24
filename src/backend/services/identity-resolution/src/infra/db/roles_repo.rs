use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::tenant_scope::tenant_of;

pub const ADMIN_ROLE_ID: Uuid = Uuid::from_u128(0xa4d1_1000_0000_4000_8000_0000_0000_0001);
pub const OWNER_ROLE_ID: Uuid = Uuid::from_u128(0xa4d1_1000_0000_4000_8000_0000_0000_0003);

/// A `LIMIT 1` probe, not `SELECT EXISTS`: the driver types an `EXISTS` scalar
/// inconsistently, and a mistyped decode fails.
pub async fn has_active_role(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    person_id: Uuid,
    role_id: Uuid,
) -> anyhow::Result<bool> {
    const SQL: &str = r"
        SELECT 1
        FROM person_roles
        WHERE insight_tenant_id = ?
          AND person_id         = ?
          AND role_id           = ?
          AND valid_to IS NULL
        LIMIT 1
    ";

    let tenant_id = tenant_of(ctx)?;
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [
            tenant_id.as_bytes().to_vec().into(),
            person_id.as_bytes().to_vec().into(),
            role_id.as_bytes().to_vec().into(),
        ],
    );

    Ok(db.query_one_raw(stmt).await?.is_some())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleScope {
    BuiltIn,
    Tenant,
}

#[derive(Debug, Clone)]
#[expect(clippy::struct_field_names)] // `role_id` is the column name
pub struct Role {
    pub role_id: Uuid,
    pub name: String,
    pub scope: RoleScope,
}

fn row_to_role(r: &sea_orm::QueryResult) -> anyhow::Result<Role> {
    let role_id: Vec<u8> = r.try_get("", "role_id")?;
    let tenant: Option<Vec<u8>> = r.try_get("", "insight_tenant_id")?;
    Ok(Role {
        role_id: Uuid::from_slice(&role_id)?,
        name: r.try_get("", "name")?,
        scope: match tenant {
            None => RoleScope::BuiltIn,
            Some(_) => RoleScope::Tenant,
        },
    })
}

pub async fn get_by_name(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    name: &str,
) -> anyhow::Result<Option<Role>> {
    const SQL: &str = r"
        SELECT role_id, insight_tenant_id, name
        FROM roles
        WHERE name = ?
          AND (insight_tenant_id IS NULL OR insight_tenant_id = ?)
        LIMIT 1
    ";
    let tenant_id = tenant_of(ctx)?;
    let stmt =
        Statement::from_sql_and_values(DbBackend::MySql, SQL, [name.into(), tenant_id.into()]);
    db.query_one_raw(stmt)
        .await?
        .as_ref()
        .map(row_to_role)
        .transpose()
}

pub async fn get_by_id(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    role_id: Uuid,
) -> anyhow::Result<Option<Role>> {
    const SQL: &str = r"
        SELECT role_id, insight_tenant_id, name
        FROM roles
        WHERE role_id = ?
          AND (insight_tenant_id IS NULL OR insight_tenant_id = ?)
        LIMIT 1
    ";
    let tenant_id = tenant_of(ctx)?;
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [role_id.as_bytes().to_vec().into(), tenant_id.into()],
    );
    db.query_one_raw(stmt)
        .await?
        .as_ref()
        .map(row_to_role)
        .transpose()
}

pub async fn active_roles_of_person(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    person_id: Uuid,
) -> anyhow::Result<Vec<Role>> {
    const SQL: &str = r"
        SELECT DISTINCT r.role_id, r.insight_tenant_id, r.name
        FROM person_roles pr
        JOIN roles r
          ON r.role_id = pr.role_id
         AND (r.insight_tenant_id IS NULL OR r.insight_tenant_id = pr.insight_tenant_id)
        WHERE pr.insight_tenant_id = ?
          AND pr.person_id         = ?
          AND pr.valid_to IS NULL
        ORDER BY r.name
    ";

    let tenant_id = tenant_of(ctx)?;
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [
            tenant_id.as_bytes().to_vec().into(),
            person_id.as_bytes().to_vec().into(),
        ],
    );

    db.query_all_raw(stmt)
        .await?
        .iter()
        .map(row_to_role)
        .collect()
}

pub async fn list_visible(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
) -> anyhow::Result<Vec<Role>> {
    const SQL: &str = r"
        SELECT role_id, insight_tenant_id, name
        FROM roles
        WHERE insight_tenant_id IS NULL OR insight_tenant_id = ?
        ORDER BY name
    ";
    let tenant_id = tenant_of(ctx)?;
    let stmt = Statement::from_sql_and_values(DbBackend::MySql, SQL, [tenant_id.into()]);
    db.query_all_raw(stmt)
        .await?
        .iter()
        .map(row_to_role)
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum InsertRoleError {
    #[error("a role of this name already exists")]
    NameTaken,
    #[error("insert role failed: {0}")]
    Insert(anyhow::Error),
    #[error("re-read of the role name failed: {0}")]
    Reread(anyhow::Error),
}

pub async fn insert_role(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    role_id: Uuid,
    name: &str,
) -> Result<(), InsertRoleError> {
    const SQL: &str = "INSERT INTO roles (role_id, insight_tenant_id, name) VALUES (?, ?, ?)";
    let tenant_id = tenant_of(ctx).map_err(|e| InsertRoleError::Insert(e.into()))?;
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [
            role_id.as_bytes().to_vec().into(),
            tenant_id.into(),
            name.into(),
        ],
    );
    let Err(insert) = db.execute_raw(stmt).await else {
        return Ok(());
    };

    match get_by_name(db, ctx, name).await {
        Ok(Some(_)) => Err(InsertRoleError::NameTaken),
        Ok(None) => Err(InsertRoleError::Insert(insert.into())),
        Err(reread) => Err(InsertRoleError::Reread(reread)),
    }
}

pub async fn try_delete_if_unused(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    role_id: Uuid,
) -> anyhow::Result<u64> {
    const SQL: &str = r"
        DELETE FROM roles
        WHERE role_id = ?
          AND insight_tenant_id = ?
          AND NOT EXISTS (
              SELECT 1 FROM person_roles
              WHERE insight_tenant_id = ? AND role_id = ? AND valid_to IS NULL
          )
    ";
    let tenant_id = tenant_of(ctx)?;
    let bytes = role_id.as_bytes().to_vec();
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [
            bytes.clone().into(),
            tenant_id.into(),
            tenant_id.into(),
            bytes.into(),
        ],
    );
    Ok(db.execute_raw(stmt).await?.rows_affected())
}

pub async fn count_active_assignments(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    role_id: Uuid,
) -> anyhow::Result<i64> {
    const SQL: &str = r"
        SELECT COUNT(*) AS c
        FROM person_roles
        WHERE insight_tenant_id = ? AND role_id = ? AND valid_to IS NULL
    ";
    let tenant_id = tenant_of(ctx)?;
    let stmt = Statement::from_sql_and_values(
        DbBackend::MySql,
        SQL,
        [tenant_id.into(), role_id.as_bytes().to_vec().into()],
    );
    match db.query_one_raw(stmt).await? {
        Some(row) => Ok(row.try_get::<i64>("", "c")?),
        None => Ok(0),
    }
}
