use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::fields::{SecretData, StoredData};
use super::model::{DisplayName, ManagedBy, Revision};
use crate::domain::connector_schedules::{Instance, Tenant};

#[derive(Debug, thiserror::Error)]
pub(crate) enum StoreError {
    #[error("another connector Secret has the name of this instance")]
    NameInUse,
    #[error("the connector Secret changed after it was read")]
    Stale,
    #[error("the connector Secret does not exist")]
    NotFound,
    #[error("the connector Secret store did not answer")]
    Unavailable(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// One instance as the store holds it.
#[derive(Debug, Clone)]
pub(crate) struct Stored {
    pub(crate) instance: Instance,
    pub(crate) display_name: String,
    pub(crate) managed_by: ManagedBy,
    pub(crate) data: StoredData,
    pub(crate) revision: Revision,
    pub(crate) created_by: Option<String>,
    pub(crate) created_at: Option<DateTime<Utc>>,
    pub(crate) updated_by: Option<String>,
    pub(crate) updated_at: Option<DateTime<Utc>>,
}

/// One instance to write. Its data comes only from validated fields.
#[derive(Debug)]
pub(crate) struct Write<'a> {
    pub(crate) tenant: Tenant,
    pub(crate) instance: &'a Instance,
    pub(crate) display_name: &'a DisplayName,
    pub(crate) data: &'a SecretData,
    pub(crate) created_by: &'a str,
    pub(crate) author: &'a str,
    pub(crate) at: DateTime<Utc>,
}

/// The store of connector instances. A credstore can replace the Kubernetes one.
#[async_trait]
pub(crate) trait ConnectorStore: Send + Sync + std::fmt::Debug {
    async fn list(&self, tenant: Tenant) -> Result<Vec<Stored>, StoreError>;

    async fn get(&self, tenant: Tenant, instance: &Instance) -> Result<Option<Stored>, StoreError> {
        let stored = self.list(tenant).await?;
        Ok(stored.into_iter().find(|stored| {
            stored
                .instance
                .matches(instance.connector(), instance.source_id())
        }))
    }

    async fn create(&self, write: &Write<'_>) -> Result<Stored, StoreError>;

    async fn update(&self, write: &Write<'_>, revision: &Revision) -> Result<Stored, StoreError>;

    async fn delete(
        &self,
        tenant: Tenant,
        instance: &Instance,
        revision: &Revision,
    ) -> Result<(), StoreError>;
}
