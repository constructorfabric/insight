use insight_clickhouse::QuotaExceeded;
use serde_json::Value;
use thiserror::Error;

use super::datasets::{DatasetStoreError, Datasets};
use super::definition::DefinitionId;
use super::kinds::dataset::state::DatasetState;
use crate::v3::store::dataset_tables::{DatasetTableError, DatasetTables, Keyed, Tenant};

mod batch;
mod wire;

#[cfg(test)]
pub(crate) use batch::RecordKey;
pub(crate) use batch::{Batch, BatchError, Landed, MAX_RECORD_BYTES, Submitted};
pub(crate) use wire::{DecodeError, Format, decode};

#[derive(Debug)]
pub(crate) struct DatasetIngest<'a> {
    datasets: &'a dyn Datasets,
    tables: &'a DatasetTables,
}

impl<'a> DatasetIngest<'a> {
    pub(crate) fn new(datasets: &'a dyn Datasets, tables: &'a DatasetTables) -> Self {
        Self { datasets, tables }
    }

    pub(crate) async fn receive(
        &self,
        tenant: Tenant,
        name: &DefinitionId,
        raw_data: &Value,
    ) -> Result<(), IngestError> {
        let table = self.ready_table(name).await?;
        let body = serde_json::to_string(raw_data)?;

        match self
            .tables
            .insert(&table, tenant, name.as_str(), &body)
            .await
        {
            Err(DatasetTableError::Vanished) => Err(IngestError::NotReady),
            other => Ok(other?),
        }
    }

    pub(crate) async fn receive_batch(
        &self,
        tenant: Tenant,
        name: &DefinitionId,
        batch: Batch,
    ) -> Result<Landed, IngestError> {
        let table = self.ready_table(name).await?;
        let received = batch.len();
        let dataset = name.clone();
        let keyed = tokio::task::spawn_blocking(move || keyed(&dataset, batch))
            .await
            .map_err(|_| IngestError::Interrupted)??;

        let ids: Vec<_> = keyed.iter().map(|record| record.id).collect();
        let landed = async {
            let stored = self
                .tables
                .stored_ids(&table, tenant, name.as_str(), &ids)
                .await?;
            let fresh: Vec<Keyed> = keyed
                .into_iter()
                .filter(|record| !stored.contains(&record.id))
                .collect();
            let count = fresh.len();
            self.tables
                .insert_batch(&table, tenant, name.as_str(), &ids, fresh)
                .await?;
            Ok::<_, DatasetTableError>(count)
        };

        match landed.await {
            Ok(stored) => Ok(Landed { received, stored }),
            Err(DatasetTableError::Vanished) => Err(IngestError::NotReady),
            Err(error) => Err(error.into()),
        }
    }

    async fn ready_table(&self, name: &DefinitionId) -> Result<String, IngestError> {
        let Some(dataset) = self.datasets.get(name).await? else {
            return Err(IngestError::NotReady);
        };

        if dataset.state != DatasetState::Ready {
            return Err(IngestError::NotReady);
        }

        dataset.physical_table.ok_or(IngestError::NotReady)
    }
}

fn keyed(dataset: &DefinitionId, batch: Batch) -> Result<Vec<Keyed>, IngestError> {
    batch
        .into_records()
        .into_iter()
        .enumerate()
        .map(|(index, (key, raw_data))| {
            let raw_data = serde_json::to_string(&raw_data)?;
            if raw_data.len() > MAX_RECORD_BYTES {
                return Err(IngestError::Batch(BatchError::TooLarge { index }));
            }
            Ok(Keyed {
                id: key.id_in(dataset),
                raw_data,
            })
        })
        .collect()
}

impl IngestError {
    pub(crate) fn spent_quota(&self) -> Option<QuotaExceeded> {
        if let Self::Table(DatasetTableError::ClickHouse(reported)) = self {
            return QuotaExceeded::from_error(reported);
        }
        None
    }
}

#[derive(Debug, Error)]
pub(crate) enum IngestError {
    #[error("no dataset of that name is ready to take records")]
    NotReady,
    #[error("the record could not be read")]
    Unreadable(#[from] serde_json::Error),
    #[error(transparent)]
    Table(#[from] DatasetTableError),
    #[error(transparent)]
    Store(#[from] DatasetStoreError),
    #[error(transparent)]
    Batch(#[from] BatchError),
    #[error("the batch was not prepared to the end")]
    Interrupted,
}

#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod tests;
