pub(crate) mod alert_schedule;
pub(crate) mod alerts;
pub(crate) mod catalog;
pub(crate) mod dataset_tables;
pub(crate) mod datasets;
pub(crate) mod definitions;
pub(crate) mod identity;
pub(crate) mod providers;
pub(crate) mod scoring;
pub(crate) mod scoring_catalog;
pub(crate) mod scoring_schedule;

use std::fmt;
use std::sync::Arc;

use crate::v3::domain::access::TenantId;

/// A store that holds the rows of every tenant. It hands out a view bound to
/// one tenant; each view reads and writes that tenant's rows only.
pub(crate) trait Tenants<T: ?Sized>: Send + Sync + fmt::Debug {
    fn of(&self, tenant: TenantId) -> Arc<T>;
}

/// The rows of every tenant, bound to one tenant per view by `bind`.
pub(crate) struct ByTenant<F>(pub(crate) F);

impl<T: ?Sized, F: Fn(TenantId) -> Arc<T> + Send + Sync> Tenants<T> for ByTenant<F> {
    fn of(&self, tenant: TenantId) -> Arc<T> {
        (self.0)(tenant)
    }
}

impl<F> fmt::Debug for ByTenant<F> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ByTenant").finish_non_exhaustive()
    }
}

/// Stands for the tenant in store SQL; [`bound`] writes the tenant in.
pub(crate) const TENANT: &str = "{tenant}";

/// Writes the view's tenant into a statement built with [`TENANT`].
///
/// SAFETY: the tenant goes in as a hex literal of a parsed UUID: hex digits
/// only, so it cannot close the literal. A statement that forgets the call
/// keeps the placeholder, which MariaDB refuses as a syntax error.
pub(crate) fn bound(tenant: TenantId, mut statement: sea_orm::Statement) -> sea_orm::Statement {
    debug_assert!(
        statement.sql.contains(TENANT),
        "every v3 statement names the tenant: {}",
        statement.sql
    );
    statement.sql = statement
        .sql
        .replace(TENANT, &format!("X'{}'", tenant.uuid().simple()));
    statement
}

/// Makes sure `table` holds the tenant's lock row, so `FOR UPDATE` on it
/// has a row to lock. Runs on its own, outside the transaction that locks:
/// inside it, two writers would share the row and deadlock on the upgrade.
pub(crate) async fn seed_lock_row<C: sea_orm::ConnectionTrait>(
    db: &C,
    tenant: TenantId,
    table: &str,
) -> Result<(), sea_orm::DbErr> {
    db.execute_raw(bound(
        tenant,
        sea_orm::Statement::from_string(
            sea_orm::DbBackend::MySql,
            format!("INSERT IGNORE INTO {table} (insight_tenant_id, id) VALUES ({TENANT}, 1)"),
        ),
    ))
    .await?;

    Ok(())
}

/// Starts a definitions write at READ COMMITTED.
///
/// SAFETY: a locked row (the tenant's lock row or the object row) or a key
/// orders these writes, not a gap lock. At REPEATABLE READ, a `DELETE` that
/// matches no row locks the gap up to the next key, which can be another
/// tenant's. Two tenants then deadlock on their `INSERT`s.
pub(crate) async fn begin_read_committed(
    db: &sea_orm::DatabaseConnection,
) -> Result<sea_orm::DatabaseTransaction, sea_orm::DbErr> {
    use sea_orm::TransactionTrait;

    db.begin_with_config(Some(sea_orm::IsolationLevel::ReadCommitted), None)
        .await
}

fn like_escaped(needle: &str) -> String {
    needle
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
