use std::collections::HashSet;

use chrono::Utc;
use clickhouse::sql::Identifier;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{DatasetTableError, DatasetTables, RecordRow, Tenant};

const STORED_IDS: &str =
    "SELECT DISTINCT id FROM ? WHERE insight_tenant_id = ? AND table_name = ? AND id IN ?";
// INVARIANT: 1,000 bound ids keep one read under the default max_query_size (256 KiB).
const STORED_IDS_PER_READ: usize = 1_000;

impl DatasetTables {
    pub(crate) async fn stored_ids(
        &self,
        table: &str,
        tenant: Tenant,
        dataset: &str,
        ids: &[Uuid],
    ) -> Result<HashSet<Uuid>, DatasetTableError> {
        let read = async {
            let mut stored = HashSet::new();
            for chunk in ids.chunks(STORED_IDS_PER_READ) {
                let found = self
                    .client
                    .tenant_query(tenant.uuid(), STORED_IDS)?
                    .bind(Identifier(table))
                    .bind(tenant.uuid())
                    .bind(dataset)
                    .bind(chunk)
                    .fetch_all::<IdRow>()
                    .await?;
                stored.extend(found.into_iter().map(|row| row.id));
            }
            Ok::<_, DatasetTableError>(stored)
        };

        tokio::time::timeout(self.read_timeout, read)
            .await
            .map_err(|_| DatasetTableError::Timeout)?
    }

    pub(crate) async fn insert_batch(
        &self,
        table: &str,
        tenant: Tenant,
        dataset: &str,
        requested: &[Uuid],
        records: Vec<Keyed>,
    ) -> Result<(), DatasetTableError> {
        if records.is_empty() {
            return Ok(());
        }
        let received_at = Utc::now();
        // INVARIANT: the token names every id the call asked for, not the ones it
        // found new: a retry whose read lags a replica carries the first call's token.
        let token = deduplication_token(tenant, dataset, requested);

        let written = async {
            let mut insert = self
                .client
                .inner()
                .insert::<RecordRow>(table)
                .await?
                .with_setting("quota_key", tenant.uuid().to_string())
                .with_setting("insert_deduplication_token", token)
                .with_timeouts(Some(self.insert.send), Some(self.insert.end));
            for record in records {
                insert
                    .write(&RecordRow {
                        insight_tenant_id: tenant.uuid(),
                        id: record.id,
                        table_name: dataset.to_owned(),
                        raw_data: record.raw_data,
                        received_at,
                    })
                    .await?;
            }
            insert.end().await?;
            Ok::<_, DatasetTableError>(())
        };

        tokio::time::timeout(self.insert.total, written)
            .await
            .map_err(|_| DatasetTableError::Timeout)?
    }
}

#[derive(Debug)]
pub(crate) struct Keyed {
    pub(crate) id: Uuid,
    pub(crate) raw_data: String,
}

fn deduplication_token(tenant: Tenant, dataset: &str, requested: &[Uuid]) -> String {
    let mut ids = requested.to_vec();
    ids.sort_unstable();
    let mut named = format!("{}\n{dataset}", tenant.uuid());
    for id in ids {
        named.push('\n');
        named.push_str(&id.simple().to_string());
    }
    Uuid::new_v5(&Uuid::NAMESPACE_OID, named.as_bytes())
        .simple()
        .to_string()
}

#[derive(Debug, Serialize, Deserialize, clickhouse::Row)]
struct IdRow {
    #[serde(with = "clickhouse::serde::uuid")]
    id: Uuid,
}

#[cfg(test)]
mod tests;
