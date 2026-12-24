use std::fmt;
use std::time::Duration;

use chrono::{DateTime, Utc};
use clickhouse::sql::Identifier;
use insight_clickhouse::{Ddl, MissingRelation, ReadOnlyReplica, TableSpec, Unfinished};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

pub(crate) const TENANT_COLUMN: &str = "insight_tenant_id";
const COLUMNS: [(&str, &str); 5] = [
    (TENANT_COLUMN, "UUID"),
    ("id", "UUID"),
    ("table_name", "String"),
    ("raw_data", "String"),
    ("received_at", "DateTime64(3, 'UTC')"),
];
const SORT_KEY: [&str; 4] = [TENANT_COLUMN, "table_name", "received_at", "id"];
const INGEST_SORTING_KEY: &str = "insight_tenant_id, table_name, received_at, id";
const LEGACY_SORTING_KEY: &str = "table_name, received_at, id";
const READ_PAGE: &str = "SELECT id, received_at, raw_data FROM ?
WHERE insight_tenant_id = ?
ORDER BY {order}, received_at DESC, id DESC
LIMIT ? OFFSET ?";
const COUNT_ROWS: &str = "SELECT count() AS total FROM ? WHERE insight_tenant_id = ?";
const READ_SHAPE: &str = "SELECT sorting_key FROM system.tables
WHERE database = currentDatabase() AND name = ?";
const DDL_TIMEOUT: Duration =
    insight_clickhouse::DDL_TASK_TIMEOUT.saturating_add(Duration::from_secs(5));
const READ_TIMEOUT_SECS: u64 = 10;
const INSERT_SEND_TIMEOUT_SECS: u64 = 10;
const INSERT_END_TIMEOUT_SECS: u64 = 30;
const INSERT_TOTAL_TIMEOUT_SECS: u64 = 35;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    Absent,
    Ingest,
    Legacy,
    Foreign,
}

pub(crate) struct DatasetTables {
    client: insight_clickhouse::Client,
    ddl_timeout: Duration,
    read_timeout: Duration,
    insert: InsertTimeouts,
    heal_range_rows: u64,
}

#[derive(Debug, Clone, Copy)]
struct InsertTimeouts {
    send: Duration,
    end: Duration,
    total: Duration,
}

impl DatasetTables {
    pub(crate) fn new(client: insight_clickhouse::Client) -> Self {
        Self {
            client,
            ddl_timeout: DDL_TIMEOUT,
            read_timeout: Duration::from_secs(READ_TIMEOUT_SECS),
            insert: InsertTimeouts {
                send: Duration::from_secs(INSERT_SEND_TIMEOUT_SECS),
                end: Duration::from_secs(INSERT_END_TIMEOUT_SECS),
                total: Duration::from_secs(INSERT_TOTAL_TIMEOUT_SECS),
            },
            heal_range_rows: heal::RANGE_ROWS,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_ddl_timeout(mut self, bound: Duration) -> Self {
        self.ddl_timeout = bound;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_heal_range_rows(mut self, rows: u64) -> Self {
        self.heal_range_rows = rows;
        self
    }

    pub(crate) async fn insert(
        &self,
        table: &str,
        tenant: Tenant,
        dataset: &str,
        raw_data: &str,
    ) -> Result<(), DatasetTableError> {
        let row = RecordRow {
            insight_tenant_id: tenant.uuid(),
            id: Uuid::now_v7(),
            table_name: dataset.to_owned(),
            raw_data: raw_data.to_owned(),
            received_at: Utc::now(),
        };

        tokio::time::timeout(self.insert.total, self.write(table, &row))
            .await
            .map_err(|_| DatasetTableError::Timeout)?
    }

    async fn write(&self, table: &str, row: &RecordRow) -> Result<(), DatasetTableError> {
        let mut insert = self
            .client
            .inner()
            .insert::<RecordRow>(table)
            .await?
            .with_timeouts(Some(self.insert.send), Some(self.insert.end));
        insert.write(row).await?;
        insert.end().await?;

        Ok(())
    }

    /// SAFETY: `order` is an expression, not a value, so it is written into
    /// the statement rather than bound. A caller only names a declared field;
    /// the expression itself is built by
    /// [`crate::v3::domain::kinds::dataset::read`], whose `literal` escapes every
    /// declared path segment into a ClickHouse string literal — including the
    /// `?` that would otherwise shift this statement's bindings.
    pub(crate) async fn page(
        &self,
        table: &str,
        tenant: Tenant,
        page: Page<'_>,
    ) -> Result<Vec<Record>, DatasetTableError> {
        let statement = READ_PAGE.replace("{order}", page.order);
        let rows = self
            .client
            .tenant_query(tenant.uuid(), &statement)?
            .bind(Identifier(table))
            .bind(tenant.uuid())
            .bind(page.limit)
            .bind(page.offset)
            .fetch_all::<PreviewRow>();
        let found = tokio::time::timeout(self.read_timeout, rows)
            .await
            .map_err(|_| DatasetTableError::Timeout)??;

        Ok(found.into_iter().map(PreviewRow::into_record).collect())
    }

    pub(crate) async fn count(
        &self,
        table: &str,
        tenant: Tenant,
    ) -> Result<u64, DatasetTableError> {
        let rows = self
            .client
            .tenant_query(tenant.uuid(), COUNT_ROWS)?
            .bind(Identifier(table))
            .bind(tenant.uuid())
            .fetch_all::<CountRow>();
        let found = tokio::time::timeout(self.read_timeout, rows)
            .await
            .map_err(|_| DatasetTableError::Timeout)??;

        Ok(found.first().map_or(0, |row| row.total))
    }

    pub(crate) async fn shape_of(&self, table: &str) -> Result<Shape, DatasetTableError> {
        let shapes = self
            .client
            .inner()
            .query(READ_SHAPE)
            .bind(table)
            .fetch_all::<ShapeRow>();
        let found = tokio::time::timeout(self.read_timeout, shapes)
            .await
            .map_err(|_| DatasetTableError::Timeout)??;

        let Some(row) = found.first() else {
            return Ok(Shape::Absent);
        };

        Ok(match row.sorting_key.as_str() {
            INGEST_SORTING_KEY => Shape::Ingest,
            LEGACY_SORTING_KEY => Shape::Legacy,
            _ => Shape::Foreign,
        })
    }

    pub(crate) async fn provision(&self, table: &str) -> Result<(), DatasetTableError> {
        let database = &self.client.config().database;
        tokio::time::timeout(
            self.read_timeout,
            self.client.assert_database_topology(database),
        )
        .await
        .map_err(|_| DatasetTableError::Timeout)??;

        match self.shape_of(table).await? {
            Shape::Foreign => return Err(DatasetTableError::NotOurs(table.to_owned())),
            Shape::Legacy => return Err(DatasetTableError::Unhealed(table.to_owned())),
            Shape::Absent | Shape::Ingest => {}
        }

        let create = self.ingest_spec(table);
        tokio::time::timeout(self.ddl_timeout, self.client.execute_ddl(&create))
            .await
            .map_err(|_| DatasetTableError::Timeout)??;

        Ok(())
    }

    fn ingest_spec(&self, table: &str) -> Ddl {
        let config = self.client.config();
        let spec =
            TableSpec::merge_tree(&config.database, table, &COLUMNS, &SORT_KEY).keep_existing();
        if config.topology.is_replicated() {
            return Ddl::create_table(spec);
        }

        Ddl::create_table(spec.setting(
            dedup::DEDUPLICATION_WINDOW_SETTING,
            dedup::DEDUPLICATION_WINDOW_BLOCKS,
        ))
    }

    pub(crate) async fn drop_table(&self, table: &str) -> Result<(), DatasetTableError> {
        let drop = Ddl::drop_table(&self.client.config().database, table);
        tokio::time::timeout(self.ddl_timeout, self.client.execute_ddl(&drop))
            .await
            .map_err(|_| DatasetTableError::Timeout)??;

        Ok(())
    }
}

impl fmt::Debug for DatasetTables {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DatasetTables")
            .field("ddl_timeout", &self.ddl_timeout)
            .field("read_timeout", &self.read_timeout)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Error)]
pub(crate) enum DatasetTableError {
    #[error("`{0}` is held by a table this service does not own")]
    NotOurs(String),
    #[error("`{0}` has no tenant column yet; run the migration")]
    Unhealed(String),
    #[error("the table a record was to land in is gone")]
    Vanished,
    #[error("the datasets database did not answer in time")]
    Timeout,
    #[error("the replica holds the dataset table read-only for now")]
    ReadOnly,
    #[error("the datasets database did not answer")]
    ClickHouse(clickhouse::error::Error),
    #[error("the dataset's table was aimed at a database this service does not own")]
    NotOurDatabase,
    #[error("the datasets database is not ready: {0}")]
    DatabaseTopology(String),
}

#[derive(Debug, Deserialize, Serialize, clickhouse::Row)]
struct ShapeRow {
    sorting_key: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct Record {
    pub(crate) id: Uuid,
    pub(crate) received_at: DateTime<Utc>,
    pub(crate) raw_data: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize, clickhouse::Row)]
struct RecordRow {
    #[serde(with = "clickhouse::serde::uuid")]
    insight_tenant_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    id: Uuid,
    table_name: String,
    raw_data: String,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    received_at: DateTime<Utc>,
}

/// The tenant a dataset record belongs to. Never the nil UUID: a row stamped
/// with it is read by no tenant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tenant(Uuid);

impl Tenant {
    pub(crate) fn new(tenant: Uuid) -> Option<Self> {
        (!tenant.is_nil()).then_some(Self(tenant))
    }

    pub(crate) fn uuid(self) -> Uuid {
        self.0
    }
}

impl From<crate::v3::domain::access::TenantId> for Tenant {
    fn from(tenant: crate::v3::domain::access::TenantId) -> Self {
        Self(tenant.uuid())
    }
}

#[derive(Debug, Serialize, Deserialize, clickhouse::Row)]
struct CountRow {
    total: u64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Page<'a> {
    pub(crate) limit: u64,
    pub(crate) offset: u64,
    pub(crate) order: &'a str,
}

#[derive(Debug, Serialize, Deserialize, clickhouse::Row)]
struct PreviewRow {
    #[serde(with = "clickhouse::serde::uuid")]
    id: Uuid,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    received_at: DateTime<Utc>,
    raw_data: String,
}

impl PreviewRow {
    fn into_record(self) -> Record {
        let raw_data = serde_json::from_str(&self.raw_data)
            .unwrap_or_else(|_| serde_json::Value::String(self.raw_data.clone()));

        Record {
            id: self.id,
            received_at: self.received_at,
            raw_data,
        }
    }
}

impl From<clickhouse::error::Error> for DatasetTableError {
    fn from(error: clickhouse::error::Error) -> Self {
        match error {
            clickhouse::error::Error::TimedOut => Self::Timeout,
            ref reported if Unfinished::from_error(reported).is_some() => Self::Timeout,
            ref reported if MissingRelation::from_error(reported).is_some() => Self::Vanished,
            ref reported if ReadOnlyReplica::from_error(reported).is_some() => Self::ReadOnly,
            error => Self::ClickHouse(error),
        }
    }
}

impl From<insight_clickhouse::Error> for DatasetTableError {
    fn from(error: insight_clickhouse::Error) -> Self {
        match error {
            insight_clickhouse::Error::Clickhouse(reported) => Self::from(reported),
            insight_clickhouse::Error::Timeout => Self::Timeout,
            insight_clickhouse::Error::InvalidQuery(_) => Self::NotOurDatabase,
            insight_clickhouse::Error::Topology(remedy) => Self::DatabaseTopology(remedy),
        }
    }
}

mod batch;
mod dedup;
mod heal;

pub(crate) use batch::Keyed;

pub(crate) use heal::{HealError, Healed};

#[cfg(test)]
mod tests;
