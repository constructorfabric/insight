use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::v3::domain::access::TenantId;
use crate::v3::domain::datasets::{
    Attempt, Dataset, DatasetPage, DatasetStoreError, Datasets, Finish, Held, Lease,
    OperationToken, Owning, Refused, Replaced, Taken, Taking, finishing, taking,
};
use crate::v3::domain::definition::{DefinitionId, Page};
use crate::v3::domain::kinds::dataset::state::{DatasetState, Operation};

#[cfg(test)]
mod tests;

type Rows = BTreeMap<String, Dataset>;

#[derive(Debug)]
pub(crate) struct MemoryDatasets {
    stored: Arc<Mutex<BTreeMap<TenantId, Rows>>>,
    now: Arc<Mutex<DateTime<Utc>>>,
    tenant: TenantId,
}

impl crate::v3::store::Tenants<dyn Datasets> for MemoryDatasets {
    fn of(&self, tenant: TenantId) -> Arc<dyn Datasets> {
        Arc::new(self.scoped(tenant))
    }
}

struct TenantRows<'a> {
    all: std::sync::MutexGuard<'a, BTreeMap<TenantId, Rows>>,
    tenant: TenantId,
}

impl std::ops::Deref for TenantRows<'_> {
    type Target = Rows;

    fn deref(&self) -> &Rows {
        self.all
            .get(&self.tenant)
            .unwrap_or_else(|| panic!("lock() inserts the tenant's rows"))
    }
}

impl std::ops::DerefMut for TenantRows<'_> {
    fn deref_mut(&mut self) -> &mut Rows {
        self.all.entry(self.tenant).or_default()
    }
}

impl MemoryDatasets {
    pub(crate) fn at(now: DateTime<Utc>) -> Self {
        Self {
            stored: Arc::default(),
            now: Arc::new(Mutex::new(now)),
            tenant: TenantId::TEST,
        }
    }

    /// The same rows and clock, seen as `tenant`.
    pub(crate) fn scoped(&self, tenant: TenantId) -> Self {
        Self {
            stored: Arc::clone(&self.stored),
            now: Arc::clone(&self.now),
            tenant,
        }
    }

    pub(crate) fn set_now(&self, now: DateTime<Utc>) {
        *self
            .now
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = now;
    }

    fn now(&self) -> DateTime<Utc> {
        *self
            .now
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn take(
        &self,
        name: &DefinitionId,
        operation: Operation,
        declaration: Option<&Value>,
    ) -> Result<Taken, DatasetStoreError> {
        let now = self.now();
        let mut stored = self.lock();

        let token = OperationToken::mint();
        let table = stored
            .get(name.as_str())
            .and_then(|dataset| dataset.physical_table.clone());
        let held = Held {
            operation,
            token: token.clone(),
            until: Lease::default().until(now),
        };

        match taking(stored.get(name.as_str()), operation, now) {
            Taking::Refuse(refusal) => return Err(refusal.into()),
            Taking::Gone => return Err(Refused::Gone.into()),
            Taking::Stands => return Ok(Taken::Stands),
            Taking::Claim => {
                stored.insert(
                    name.as_str().to_owned(),
                    Dataset {
                        name: name.clone(),
                        declaration: declaration.cloned().unwrap_or_default(),
                        state: DatasetState::Claimed,
                        physical_table: None,
                        held: Some(held),
                        updated_at: now,
                    },
                );
            }
            Taking::Take(state) => {
                let Some(dataset) = stored.get_mut(name.as_str()) else {
                    return Err(Refused::Gone.into());
                };
                dataset.state = state;
                dataset.held = Some(held);
                dataset.updated_at = now;
                if let Some(declaration) = declaration {
                    dataset.declaration = declaration.clone();
                }
            }
        }

        Ok(Taken::Attempt(Attempt { token, table }))
    }

    fn lock(&self) -> TenantRows<'_> {
        let mut all = self
            .stored
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        all.entry(self.tenant).or_default();

        TenantRows {
            all,
            tenant: self.tenant,
        }
    }
}

#[async_trait]
impl Datasets for MemoryDatasets {
    async fn get(&self, name: &DefinitionId) -> Result<Option<Dataset>, DatasetStoreError> {
        Ok(self.lock().get(name.as_str()).cloned())
    }

    async fn list(&self) -> Result<Vec<String>, DatasetStoreError> {
        Ok(self.lock().keys().cloned().collect())
    }

    async fn page(&self, needle: &str, page: Page) -> Result<DatasetPage, DatasetStoreError> {
        let held = self.lock();
        let matched: Vec<&Dataset> = held
            .values()
            .filter(|dataset| dataset.state == DatasetState::Ready)
            .filter(|dataset| matches(dataset, needle))
            .collect();

        let total = matched.len() as u64;
        let datasets = matched
            .into_iter()
            .skip(usize::try_from(page.offset()).unwrap_or(usize::MAX))
            .take(usize::try_from(page.limit()).unwrap_or(usize::MAX))
            .cloned()
            .collect();

        Ok(DatasetPage { datasets, total })
    }

    async fn take_create(
        &self,
        name: &DefinitionId,
        declaration: &Value,
    ) -> Result<Taken, DatasetStoreError> {
        self.take(name, Operation::Create, Some(declaration))
    }

    async fn take_remove(&self, name: &DefinitionId) -> Result<Attempt, DatasetStoreError> {
        match self.take(name, Operation::Remove, None)? {
            Taken::Attempt(attempt) => Ok(attempt),
            Taken::Stands => Err(Refused::Gone.into()),
        }
    }

    async fn replace(
        &self,
        name: &DefinitionId,
        declaration: &Value,
    ) -> Result<Replaced, DatasetStoreError> {
        let now = self.now();
        let mut stored = self.lock();
        let Some(dataset) = stored
            .get_mut(name.as_str())
            .filter(|dataset| dataset.state == DatasetState::Ready)
        else {
            return Ok(Replaced::Gone);
        };
        dataset.declaration = declaration.clone();
        dataset.updated_at = now;

        Ok(Replaced::Done)
    }

    async fn finish(
        &self,
        name: &DefinitionId,
        token: &OperationToken,
        finish: Finish,
    ) -> Result<Owning, DatasetStoreError> {
        let now = self.now();
        let mut stored = self.lock();

        if finishing(stored.get(name.as_str()), token) == Owning::Lost {
            return Ok(Owning::Lost);
        }

        match finish {
            Finish::Provisioned(table) => {
                if let Some(dataset) = stored.get_mut(name.as_str()) {
                    dataset.physical_table = Some(table);
                    dataset.updated_at = now;
                }
            }
            Finish::Ready => {
                if let Some(dataset) = stored.get_mut(name.as_str()) {
                    dataset.state = DatasetState::Ready;
                    dataset.held = None;
                    dataset.updated_at = now;
                }
            }
            Finish::Removed => {
                stored.remove(name.as_str());
            }
        }

        Ok(Owning::Held)
    }
}

fn matches(dataset: &Dataset, needle: &str) -> bool {
    let needle = needle.trim();
    if needle.is_empty() {
        return true;
    }

    dataset.name.as_str().contains(needle) || dataset.declaration.to_string().contains(needle)
}
