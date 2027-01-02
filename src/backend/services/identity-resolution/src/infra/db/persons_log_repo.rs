use async_trait::async_trait;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::entities::persons;
use super::tenant_scope::tenant_of;
use crate::domain::sync_service::{PersonsLogReader, PersonsLogRow};

pub struct MariaDbPersonsLogReader<'a> {
    db: &'a DatabaseConnection,
}

impl<'a> MariaDbPersonsLogReader<'a> {
    #[must_use]
    pub fn new(db: &'a DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl PersonsLogReader for MariaDbPersonsLogReader<'_> {
    async fn tenants(&self) -> anyhow::Result<Vec<Uuid>> {
        let tenants: Vec<Vec<u8>> = persons::Entity::find()
            .select_only()
            .column(persons::Column::InsightTenantId)
            .distinct()
            .order_by_asc(persons::Column::InsightTenantId)
            .into_tuple()
            .all(self.db)
            .await?;
        tenants
            .iter()
            .map(|bytes| {
                Uuid::from_slice(bytes)
                    .map_err(|e| anyhow::anyhow!("persons.insight_tenant_id is not a UUID: {e}"))
            })
            .collect()
    }

    async fn read_all(&self) -> anyhow::Result<Vec<PersonsLogRow>> {
        let models = persons::Entity::find()
            .order_by_asc(persons::Column::Id)
            .all(self.db)
            .await?;
        models.into_iter().map(map_row).collect()
    }

    async fn read_tenant(&self, ctx: &SecurityContext) -> anyhow::Result<Vec<PersonsLogRow>> {
        let tenant = tenant_of(ctx)?;
        let models = persons::Entity::find()
            .filter(persons::Column::InsightTenantId.eq(tenant.as_bytes().to_vec()))
            .order_by_asc(persons::Column::Id)
            .all(self.db)
            .await?;
        models.into_iter().map(map_row).collect()
    }

    async fn latest_id(&self, ctx: &SecurityContext) -> anyhow::Result<Option<u64>> {
        let tenant = tenant_of(ctx)?;
        let latest = persons::Entity::find()
            .filter(persons::Column::InsightTenantId.eq(tenant.as_bytes().to_vec()))
            .order_by_desc(persons::Column::Id)
            .one(self.db)
            .await?;
        Ok(latest.map(|m| m.id))
    }
}

fn map_row(m: persons::Model) -> anyhow::Result<PersonsLogRow> {
    Ok(PersonsLogRow {
        id: m.id,
        value_type: m.value_type,
        insight_source_type: m.insight_source_type,
        insight_source_id: uuid16(&m.insight_source_id, "insight_source_id", m.id)?,
        insight_tenant_id: uuid16(&m.insight_tenant_id, "insight_tenant_id", m.id)?,
        value_id: m.value_id,
        value_full_text: m.value_full_text,
        value: m.value,
        value_effective: m.value_effective,
        person_id: uuid16(&m.person_id, "person_id", m.id)?,
        author_person_id: uuid16(&m.author_person_id, "author_person_id", m.id)?,
        reason: m.reason,
        created_at: m.created_at,
    })
}

fn uuid16(bytes: &[u8], column: &str, row_id: u64) -> anyhow::Result<Uuid> {
    Uuid::from_slice(bytes)
        .map_err(|e| anyhow::anyhow!("persons.{column} of row id={row_id} is not a UUID: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid16_rejects_wrong_length() {
        assert!(uuid16(&[0u8; 15], "person_id", 42).is_err());
        assert!(uuid16(Uuid::from_u128(7).as_bytes(), "person_id", 42).is_ok());
    }
}
