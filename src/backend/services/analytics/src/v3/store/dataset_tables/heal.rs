use std::ops::Range;
use std::time::Duration;

use chrono::Utc;
use clickhouse::sql::Identifier;
use insight_clickhouse::{Ddl, SYNC_TIMEOUT, TableSpec};
use thiserror::Error;

use self::stage::Stage;
use super::{
    COLUMNS, DatasetTableError, DatasetTables, INGEST_SORTING_KEY, LEGACY_SORTING_KEY, SORT_KEY,
    Shape, Tenant,
};

const SCRATCH_SUFFIX: &str = "__heal";
const TABLES_KEYED_BY: &str = "SELECT name FROM system.tables
WHERE database = currentDatabase() AND startsWith(name, 'ds_') AND NOT endsWith(name, '__heal')
AND sorting_key = ?
ORDER BY name";
const SCRATCH_TABLES: &str = "SELECT name FROM system.tables
WHERE database = currentDatabase() AND startsWith(name, 'ds_') AND endsWith(name, ?)
ORDER BY name";
const COUNT_UNSTAMPED: &str = "SELECT count() FROM ? WHERE insight_tenant_id = toUUID('00000000-0000-0000-0000-000000000000')";
const READ_COMMENT: &str = "SELECT comment FROM system.tables
WHERE database = currentDatabase() AND name = ?";
const HOURS_HELD: &str =
    "SELECT toUInt32(toUnixTimestamp(toStartOfHour(received_at))) AS hour, count()
FROM ? GROUP BY hour ORDER BY hour";
const COPY_MISSING: &str =
    "INSERT INTO ? (insight_tenant_id, id, table_name, raw_data, received_at)
SELECT {tenant}, id, table_name, raw_data, received_at FROM ?
WHERE received_at >= toDateTime(?, 'UTC') AND received_at < toDateTime(?, 'UTC')
AND id NOT IN (SELECT id FROM ? WHERE received_at >= toDateTime(?, 'UTC') AND received_at < toDateTime(?, 'UTC'))";
const COUNT_MISSING: &str = "SELECT count() FROM ?
WHERE received_at >= toDateTime(?, 'UTC') AND received_at < toDateTime(?, 'UTC')
AND id NOT IN (SELECT id FROM ? WHERE received_at >= toDateTime(?, 'UTC') AND received_at < toDateTime(?, 'UTC'))";
const COPY_TIMEOUT_SECS: u64 = 600;
pub(super) const RANGE_ROWS: u64 = 1_000_000;

/// The tenant a copied row gets, by the shape of the table it comes from.
#[derive(Debug, Clone, Copy)]
enum Stamp {
    /// A table without the tenant column: every row gets the install tenant.
    Legacy,
    /// A table with the tenant column: a row without a tenant gets the
    /// install tenant, every other row keeps its own.
    Unstamped,
}

impl Stamp {
    fn of(shape: Shape) -> Option<Self> {
        match shape {
            Shape::Legacy => Some(Self::Legacy),
            Shape::Ingest => Some(Self::Unstamped),
            Shape::Absent | Shape::Foreign => None,
        }
    }

    fn sql(self, template: &str) -> String {
        let tenant = match self {
            Self::Legacy => "toUUID(?)",
            Self::Unstamped => {
                "if(insight_tenant_id = toUUID('00000000-0000-0000-0000-000000000000'), \
                 toUUID(?), insight_tenant_id)"
            }
        };
        template.replace("{tenant}", tenant)
    }
}

/// What one heal changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Healed {
    pub(crate) rebuilt: Vec<String>,
    pub(crate) restamped: Vec<String>,
    pub(crate) windowed: Vec<String>,
}

impl Healed {
    fn add(&mut self, table: String, stamp: Stamp) {
        match stamp {
            Stamp::Legacy => self.rebuilt.push(table),
            Stamp::Unstamped => self.restamped.push(table),
        }
    }
}

#[derive(Debug, Error)]
pub(crate) enum HealError {
    #[error(
        "{0} dataset tables need the tenant of this install, and gears.insight-v3-core.config.tenant_id is empty. Set it and run the migration again"
    )]
    NoInstallTenant(usize),
    #[error("{missing} rows of `{from}` are not in `{table}` after the copy")]
    TopUpShort {
        table: String,
        from: String,
        missing: u64,
    },
    #[error(transparent)]
    Table(#[from] DatasetTableError),
}

impl From<clickhouse::error::Error> for HealError {
    fn from(error: clickhouse::error::Error) -> Self {
        Self::Table(error.into())
    }
}

impl From<insight_clickhouse::Error> for HealError {
    fn from(error: insight_clickhouse::Error) -> Self {
        Self::Table(error.into())
    }
}

impl DatasetTables {
    /// Gives every dataset table the tenant column first in its sort key, and
    /// gives the install tenant to rows written without one. Idempotent: a run
    /// stopped at any step is continued by the next.
    pub(crate) async fn heal(&self, install: Option<Tenant>) -> Result<Healed, HealError> {
        let leftovers = self.names(SCRATCH_TABLES, SCRATCH_SUFFIX).await?;
        for scratch in &leftovers {
            if self.shape_of(scratch).await? == Shape::Foreign {
                return Err(DatasetTableError::NotOurs(scratch.clone()).into());
            }
        }
        let legacy = self.names(TABLES_KEYED_BY, LEGACY_SORTING_KEY).await?;
        let unstamped = self.unstamped().await?;

        let work = leftovers.len() + legacy.len() + unstamped.len();
        if work == 0 {
            return Ok(Healed::default());
        }
        let Some(tenant) = install else {
            return Err(HealError::NoInstallTenant(work));
        };

        let mut healed = Healed::default();
        for scratch in leftovers {
            if let Some((table, stamp)) = self.finish(&scratch, tenant).await? {
                healed.add(table, stamp);
            }
        }
        for table in self.names(TABLES_KEYED_BY, LEGACY_SORTING_KEY).await? {
            self.rebuild(&table, Stamp::Legacy, tenant).await?;
            healed.add(table, Stamp::Legacy);
        }
        for table in self.unstamped().await? {
            self.rebuild(&table, Stamp::Unstamped, tenant).await?;
            healed.add(table, Stamp::Unstamped);
        }

        Ok(healed)
    }

    async fn unstamped(&self) -> Result<Vec<String>, HealError> {
        let mut unstamped = Vec::new();
        for table in self.names(TABLES_KEYED_BY, INGEST_SORTING_KEY).await? {
            if self.synced_count(COUNT_UNSTAMPED, &table).await? > 0 {
                unstamped.push(table);
            }
        }
        Ok(unstamped)
    }

    /// Continues the heal that left `scratch`. Returns the table it rebuilt,
    /// if the heal stopped before the exchange.
    async fn finish(
        &self,
        scratch: &str,
        tenant: Tenant,
    ) -> Result<Option<(String, Stamp)>, HealError> {
        let Some(table) = scratch.strip_suffix(SCRATCH_SUFFIX) else {
            return Ok(None);
        };
        let Some(from) = Stamp::of(self.shape_of(scratch).await?) else {
            return Ok(None);
        };
        let Some(into) = Stamp::of(self.shape_of(table).await?) else {
            self.ddl(&Ddl::drop_table(self.database(), scratch)).await?;
            return Ok(None);
        };

        let at = stage::stage(&self.comment(scratch).await?, &self.comment(table).await?);
        match (at, into) {
            (Stage::BeforeExchange, _) => {
                self.rebuild(table, into, tenant).await?;
                Ok(Some((table.to_owned(), into)))
            }
            (Stage::AfterExchange, Stamp::Unstamped) => {
                self.top_up(table, scratch, from, tenant).await?;
                self.ddl(&Ddl::drop_table(self.database(), scratch)).await?;
                Ok(None)
            }
            (Stage::AfterExchange, Stamp::Legacy) => {
                self.ddl(&Ddl::drop_table(self.database(), scratch)).await?;
                Ok(None)
            }
        }
    }

    /// Copies `table` into its scratch table one range at a time, exchanges
    /// the two, then copies the rows that writers added meanwhile. A scratch
    /// table that already exists keeps its rows and its mark: the copy
    /// continues from it.
    async fn rebuild(&self, table: &str, stamp: Stamp, tenant: Tenant) -> Result<(), HealError> {
        let scratch = format!("{table}{SCRATCH_SUFFIX}");
        let create = TableSpec::merge_tree(self.database(), &scratch, &COLUMNS, &SORT_KEY)
            .keep_existing()
            .comment(&stage::mark(Utc::now().timestamp_millis()));
        self.ddl(&Ddl::create_table(create)).await?;

        // INVARIANT: no check before the exchange. Writers still add rows to
        // `table`; after the exchange those rows are in the scratch table, and
        // the checked top-up takes them over.
        self.copy_missing(&scratch, table, stamp, tenant).await?;
        self.ddl(&Ddl::exchange_tables(self.database(), table, &scratch))
            .await?;
        self.top_up(table, &scratch, stamp, tenant).await?;
        self.ddl(&Ddl::drop_table(self.database(), &scratch))
            .await?;

        tracing::info!(
            table,
            "the dataset table was rebuilt with a tenant on each row"
        );
        Ok(())
    }

    /// Compares the ids one `received_at` range at a time, so that memory
    /// does not grow with the table.
    async fn top_up(
        &self,
        into: &str,
        from: &str,
        stamp: Stamp,
        tenant: Tenant,
    ) -> Result<(), HealError> {
        let ranges = self.copy_missing(into, from, stamp, tenant).await?;

        self.sync(into).await?;
        let mut missing = 0;
        for range in &ranges {
            missing += self.missing(into, from, range).await?;
        }
        if missing > 0 {
            return Err(HealError::TopUpShort {
                table: into.to_owned(),
                from: from.to_owned(),
                missing,
            });
        }
        Ok(())
    }

    /// Copies the rows of `from` that `into` does not hold, one range at a
    /// time. Returns the ranges.
    async fn copy_missing(
        &self,
        into: &str,
        from: &str,
        stamp: Stamp,
        tenant: Tenant,
    ) -> Result<Vec<Range<u32>>, HealError> {
        self.sync(from).await?;
        self.sync(into).await?;
        let ranges = ranges::ranges(&self.hours_held(from).await?, self.heal_range_rows);

        let copy_missing = stamp.sql(COPY_MISSING);
        for range in &ranges {
            self.copy(
                self.client
                    .system_quorum_copy(&copy_missing)
                    .bind(Identifier(into))
                    .bind(tenant.uuid().to_string())
                    .bind(Identifier(from))
                    .bind(range.start)
                    .bind(range.end)
                    .bind(Identifier(into))
                    .bind(range.start)
                    .bind(range.end),
            )
            .await?;
        }

        Ok(ranges)
    }

    async fn comment(&self, table: &str) -> Result<String, HealError> {
        let comments = self
            .client
            .system_query(READ_COMMENT)
            .bind(table)
            .fetch_all::<String>();
        let found = tokio::time::timeout(self.read_timeout, comments)
            .await
            .map_err(|_| DatasetTableError::Timeout)??;
        Ok(found.into_iter().next().unwrap_or_default())
    }

    pub(super) async fn names(&self, sql: &str, bound: &str) -> Result<Vec<String>, HealError> {
        let names = self
            .client
            .system_query(sql)
            .bind(bound)
            .fetch_all::<String>();
        Ok(tokio::time::timeout(self.read_timeout, names)
            .await
            .map_err(|_| DatasetTableError::Timeout)??)
    }

    /// Counts after every replica holds every part of `table`, so the count
    /// includes rows written without a quorum on another replica.
    async fn synced_count(&self, sql: &str, table: &str) -> Result<u64, HealError> {
        self.sync(table).await?;
        let total = self
            .client
            .system_query(sql)
            .bind(Identifier(table))
            .fetch_one::<u64>();
        Ok(tokio::time::timeout(self.read_timeout, total)
            .await
            .map_err(|_| DatasetTableError::Timeout)??)
    }

    async fn hours_held(&self, table: &str) -> Result<Vec<(u32, u64)>, HealError> {
        let hours = self
            .client
            .system_query(HOURS_HELD)
            .bind(Identifier(table))
            .with_setting("max_execution_time", COPY_TIMEOUT_SECS.to_string())
            .fetch_all::<(u32, u64)>();
        Ok(tokio::time::timeout(copy_timeout(), hours)
            .await
            .map_err(|_| DatasetTableError::Timeout)??)
    }

    async fn missing(
        &self,
        table: &str,
        scratch: &str,
        range: &Range<u32>,
    ) -> Result<u64, HealError> {
        let missing = self
            .client
            .system_query(COUNT_MISSING)
            .bind(Identifier(scratch))
            .bind(range.start)
            .bind(range.end)
            .bind(Identifier(table))
            .bind(range.start)
            .bind(range.end)
            .with_setting("max_execution_time", COPY_TIMEOUT_SECS.to_string())
            .fetch_one::<u64>();
        Ok(tokio::time::timeout(copy_timeout(), missing)
            .await
            .map_err(|_| DatasetTableError::Timeout)??)
    }

    async fn sync(&self, table: &str) -> Result<(), HealError> {
        let bound = SYNC_TIMEOUT.saturating_add(Duration::from_secs(5));
        tokio::time::timeout(bound, self.client.sync_every_replica(table))
            .await
            .map_err(|_| DatasetTableError::Timeout)??;
        Ok(())
    }

    async fn copy(&self, statement: clickhouse::query::Query) -> Result<(), HealError> {
        let bounded = statement.with_setting("max_execution_time", COPY_TIMEOUT_SECS.to_string());
        tokio::time::timeout(copy_timeout(), bounded.execute())
            .await
            .map_err(|_| DatasetTableError::Timeout)??;
        Ok(())
    }

    pub(super) async fn ddl(&self, ddl: &Ddl) -> Result<(), HealError> {
        tokio::time::timeout(self.ddl_timeout, self.client.execute_ddl(ddl))
            .await
            .map_err(|_| DatasetTableError::Timeout)??;
        Ok(())
    }

    pub(super) fn database(&self) -> &str {
        &self.client.config().database
    }
}

fn copy_timeout() -> Duration {
    Duration::from_secs(COPY_TIMEOUT_SECS + 5)
}

mod ranges;
mod stage;

#[cfg(test)]
mod tests;
