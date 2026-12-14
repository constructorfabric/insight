use sea_orm::DatabaseConnection;
use sea_orm::sqlx::{MySql, pool::PoolConnection};

use super::{Error, Instance, Tenant};

#[derive(Debug)]
pub(crate) struct InstanceLock {
    connection: PoolConnection<MySql>,
    name: String,
}

pub(crate) async fn acquire(
    db: &DatabaseConnection,
    tenant: Tenant,
    instance: &Instance,
) -> Result<InstanceLock, Error> {
    let mut connection = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        db.get_mysql_connection_pool().acquire(),
    )
    .await
    .map_err(|_| Error::LockBusy)??;
    connection.close_on_drop();
    let name: String = bounded(
        1,
        sea_orm::sqlx::query_scalar("SELECT SHA2(CONCAT(DATABASE(), '/', ?), 256)")
            .bind(key(tenant, instance))
            .fetch_one(&mut *connection),
    )
    .await?;
    let acquired: Option<i64> = bounded(
        6,
        sea_orm::sqlx::query_scalar(
            "SET STATEMENT max_statement_time=6 FOR SELECT CAST(GET_LOCK(?, 5) AS SIGNED)",
        )
        .bind(&name)
        .fetch_one(&mut *connection),
    )
    .await?;
    if acquired != Some(1) {
        return Err(Error::LockBusy);
    }
    Ok(InstanceLock { connection, name })
}

// INVARIANT: reconcile-connectors schedule_lock.instance_lock builds the same key.
fn key(tenant: Tenant, instance: &Instance) -> String {
    format!(
        "{tenant}/{}/{}",
        instance.connector.as_str(),
        instance.source_id.as_str()
    )
}

impl InstanceLock {
    pub(crate) async fn release(mut self) -> Result<(), Error> {
        let released: Option<i64> = bounded(
            1,
            sea_orm::sqlx::query_scalar("SELECT CAST(RELEASE_LOCK(?) AS SIGNED)")
                .bind(&self.name)
                .fetch_one(&mut *self.connection),
        )
        .await?;
        if released != Some(1) {
            return Err(Error::LockBusy);
        }
        Ok(())
    }
}

async fn bounded<T>(
    seconds: u64,
    operation: impl std::future::Future<Output = Result<T, sea_orm::sqlx::Error>>,
) -> Result<T, Error> {
    tokio::time::timeout(std::time::Duration::from_secs(seconds), operation)
        .await
        .map_err(|_| sea_orm::sqlx::Error::PoolTimedOut)?
        .map_err(Error::from)
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    #[test]
    fn the_lock_key_names_the_tenant_as_reconcile_does() -> Result<(), Box<dyn std::error::Error>> {
        let tenant = Tenant::parse(Uuid::parse_str("11111111-1111-4111-8111-111111111111")?)
            .ok_or("tenant")?;
        let instance = Instance::parse("example", "main")?;
        assert_eq!(
            key(tenant, &instance),
            "11111111-1111-4111-8111-111111111111/example/main"
        );
        Ok(())
    }
}
