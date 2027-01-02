use std::time::Duration;

use chrono::{SubsecRound, Utc};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter,
    SqlErr,
};
use uuid::Uuid;

use super::{Change, Error, Instance, Resources, Revision, Tenant};
use crate::infra::db::entities::connector_schedules::{ActiveModel, Column, Entity, Model};

pub(super) async fn read(
    db: &DatabaseConnection,
    timeout: Duration,
    tenant: Tenant,
    instance: &Instance,
) -> Result<Option<Model>, Error> {
    bounded(timeout, read_row(db, tenant, instance)).await
}

async fn read_row(
    db: &DatabaseConnection,
    tenant: Tenant,
    instance: &Instance,
) -> Result<Option<Model>, Error> {
    Ok(Entity::find()
        .filter(Column::InsightTenantId.eq(tenant.id()))
        .filter(Column::Connector.eq(instance.connector.as_str()))
        .filter(Column::SourceId.eq(instance.source_id.as_str()))
        .one(db)
        .await?)
}

pub(super) async fn write(
    db: &DatabaseConnection,
    timeout: Duration,
    tenant: Tenant,
    instance: &Instance,
    expected: Revision,
    change: Change,
    caller: Uuid,
) -> Result<Option<Model>, Error> {
    bounded(
        timeout,
        write_row(db, tenant, instance, expected, change, caller),
    )
    .await
}

async fn write_row(
    db: &DatabaseConnection,
    tenant: Tenant,
    instance: &Instance,
    expected: Revision,
    change: Change,
    caller: Uuid,
) -> Result<Option<Model>, Error> {
    let current = read_row(db, tenant, instance).await?;
    let revision = current.as_ref().map_or(0, |row| row.revision);
    if expected.0 != revision {
        return Err(Error::Stale(revision));
    }
    let stored: Vec<String> = current
        .as_ref()
        .map(|row| serde_json::from_value(row.crons.clone()).map_err(Error::StoredCrons))
        .transpose()?
        .unwrap_or_default();
    let stored_resources =
        Resources::stored(current.as_ref().and_then(|row| row.resources.as_ref()))?;
    let schedule_change = !matches!(change, Change::Resources(_));
    let (crons, resources) = match change {
        Change::Put(crons) => (crons.into_vec(), stored_resources.clone()),
        Change::Delete => (Vec::new(), stored_resources.clone()),
        Change::Resources(patch) => (stored.clone(), patch.merge(&stored_resources)),
    };
    if resources == stored_resources
        && (stored == crons
            || (stored.len() == crons.len()
                && stored
                    .iter()
                    .zip(&crons)
                    .all(|(stored, requested)| super::validation::normalize(stored) == *requested)))
    {
        return Ok(current);
    }
    let revision = expected.0.checked_add(1).ok_or(Error::RevisionExhausted)?;
    let previous_schedule = current.as_ref().filter(|_| !schedule_change);
    let row = Model {
        insight_tenant_id: tenant.id(),
        connector: instance.connector.as_str().to_owned(),
        source_id: instance.source_id.as_str().to_owned(),
        crons: serde_json::json!(crons),
        resources: (!resources.is_empty()).then(|| serde_json::json!(resources)),
        revision,
        has_schedule_revision: schedule_change
            || current
                .as_ref()
                .is_some_and(|row| row.has_schedule_revision),
        updated_by: previous_schedule.map_or(caller, |row| row.updated_by),
        updated_at: previous_schedule
            .map_or_else(|| Utc::now().trunc_subsecs(3), |row| row.updated_at),
    };
    let active = ActiveModel {
        insight_tenant_id: Set(row.insight_tenant_id),
        connector: Set(row.connector.clone()),
        source_id: Set(row.source_id.clone()),
        crons: Set(row.crons.clone()),
        resources: Set(row.resources.clone()),
        has_schedule_revision: Set(row.has_schedule_revision),
        revision: Set(row.revision),
        updated_by: Set(row.updated_by),
        updated_at: Set(row.updated_at),
    };
    if expected.0 == 0 {
        match Entity::insert(active).exec(db).await {
            Ok(_) => return Ok(Some(row)),
            Err(error) if matches!(error.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                return Err(stale(db, tenant, instance).await?);
            }
            Err(error) => return Err(error.into()),
        }
    }
    let result = Entity::update_many()
        .set(active)
        .filter(Column::InsightTenantId.eq(tenant.id()))
        .filter(Column::Connector.eq(instance.connector.as_str()))
        .filter(Column::SourceId.eq(instance.source_id.as_str()))
        .filter(Column::Revision.eq(expected.0))
        .exec(db)
        .await?;
    if result.rows_affected != 1 {
        return Err(stale(db, tenant, instance).await?);
    }
    Ok(Some(row))
}

pub(super) async fn restore(
    db: &DatabaseConnection,
    timeout: Duration,
    tenant: Tenant,
    instance: &Instance,
    previous: Option<Model>,
) -> Result<(), Error> {
    bounded(timeout, restore_row(db, tenant, instance, previous)).await
}

async fn restore_row(
    db: &DatabaseConnection,
    tenant: Tenant,
    instance: &Instance,
    previous: Option<Model>,
) -> Result<(), Error> {
    let Some(previous) = previous else {
        Entity::delete_many()
            .filter(Column::InsightTenantId.eq(tenant.id()))
            .filter(Column::Connector.eq(instance.connector.as_str()))
            .filter(Column::SourceId.eq(instance.source_id.as_str()))
            .exec(db)
            .await?;
        return Ok(());
    };
    let active: ActiveModel = previous.into();
    let result = Entity::update_many()
        .set(active.reset_all())
        .filter(Column::InsightTenantId.eq(tenant.id()))
        .filter(Column::Connector.eq(instance.connector.as_str()))
        .filter(Column::SourceId.eq(instance.source_id.as_str()))
        .exec(db)
        .await?;
    if result.rows_affected != 1 {
        return Err(sea_orm::DbErr::Custom("schedule row could not be restored".to_owned()).into());
    }
    Ok(())
}

async fn bounded<T>(
    timeout: Duration,
    operation: impl std::future::Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    tokio::time::timeout(timeout, operation)
        .await
        .map_err(|_| sea_orm::DbErr::Custom("schedule database operation timed out".to_owned()))?
}

async fn stale(
    db: &DatabaseConnection,
    tenant: Tenant,
    instance: &Instance,
) -> Result<Error, Error> {
    let current = read_row(db, tenant, instance).await?;
    Ok(Error::Stale(current.map_or(0, |row| row.revision)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn repository_network_waits_end_after_two_seconds() {
        let started = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            bounded::<()>(super::super::DB_TIMEOUT, std::future::pending()),
        )
        .await;
        assert!(matches!(result, Ok(Err(Error::Database(_)))));
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(2));
    }
}
