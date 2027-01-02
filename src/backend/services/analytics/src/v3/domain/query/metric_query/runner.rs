use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::compiler::CUT_COLUMN;
use super::engine::TableEngine;
use super::field::{Unit, coerce_value};
use super::filter::FilterBind;
use super::people::People;
use super::{CompiledQuery, QueryScope, UndatedQuery};
use crate::v3::domain::access::{PersonId, TenantId};
use crate::v3::domain::query::time_window::Period;
use crate::v3::domain::query::undated::UndatedCount;

const READ_RELATION: &str = "SELECT t.engine AS engine,
countIf(c.name = 'insight_tenant_id') AS tenant_columns
FROM system.tables AS t
LEFT JOIN system.columns AS c ON c.database = t.database AND c.table = t.name
WHERE t.database = if(empty(?), currentDatabase(), ?) AND t.name = ?
GROUP BY t.engine";
const READ_UUID: &str = "SELECT toString(uuid) AS uuid FROM system.tables
WHERE database = if(empty(?), currentDatabase(), ?) AND name = ?";
const FILL_BY_SORTING_PREFIX: &str = "use_with_fill_by_sorting_prefix";
const FETCH_TIMEOUT_SECS: u64 = 30;
const MAX_RESULT_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub(crate) struct RunResult {
    pub(crate) columns: Vec<String>,
    pub(crate) rows: Vec<Vec<serde_json::Value>>,
    pub(crate) percents: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) units: BTreeMap<String, Unit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) undated: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) clock: Option<crate::v3::domain::kinds::metric::answerable::EffectiveClock>,
    #[serde(flatten)]
    pub(crate) periods: Option<RunPeriods>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) reached_limit: bool,
}

// INVARIANT: a client that reads `row` as the value of its period never meets a period of many rows.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum RunPeriods {
    OneRowEach { periods: Vec<PeriodRow> },
    ManyRowsEach { period_rows: Vec<PeriodRows> },
}

#[derive(Debug, Serialize)]
pub(crate) struct PeriodRow {
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    complete: bool,
    row: Option<usize>,
}

#[derive(Debug, Serialize)]
pub(crate) struct PeriodRows {
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    complete: bool,
    rows: Vec<usize>,
}

impl RunPeriods {
    pub(crate) fn of(periods: Vec<Period>, one_row_per_period: bool) -> Self {
        if one_row_per_period {
            let periods = periods
                .into_iter()
                .map(|period| PeriodRow {
                    row: period.row(),
                    start: period.start,
                    end: period.end,
                    complete: period.complete,
                })
                .collect();
            return Self::OneRowEach { periods };
        }

        let period_rows = periods
            .into_iter()
            .map(|period| PeriodRows {
                start: period.start,
                end: period.end,
                complete: period.complete,
                rows: period.rows,
            })
            .collect();
        Self::ManyRowsEach { period_rows }
    }
}

#[derive(Debug, Deserialize, clickhouse::Row)]
struct RelationRow {
    engine: String,
    tenant_columns: u64,
}

#[derive(Debug, Deserialize, clickhouse::Row)]
struct UuidRow {
    uuid: String,
}

#[derive(Debug, Deserialize)]
struct ResultMeta {
    name: String,
}

#[derive(Debug, Deserialize)]
struct ClickHouseJsonResult {
    meta: Vec<ResultMeta>,
    data: Vec<serde_json::Map<String, serde_json::Value>>,
}

/// The warehouse reads of every tenant. [`Warehouse::of`] binds them to one.
pub(crate) struct Warehouse {
    client: insight_clickhouse::Client,
    people: People,
    datasets_database: String,
}

impl Warehouse {
    pub(crate) fn new(
        client: insight_clickhouse::Client,
        people: People,
        datasets_database: impl Into<String>,
    ) -> Self {
        Self {
            client,
            people,
            datasets_database: datasets_database.into(),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_tests(client: insight_clickhouse::Client, people: People) -> Self {
        Self::new(client, people, "insight_datasets")
    }

    pub(crate) fn of(&self, tenant: TenantId) -> MetricRunner {
        MetricRunner {
            client: self.client.clone(),
            fetch_timeout: Duration::from_secs(FETCH_TIMEOUT_SECS),
            scope: QueryScope::new(tenant, self.people.clone(), &self.datasets_database),
        }
    }
}

impl fmt::Debug for Warehouse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Warehouse")
            .field("people", &self.people)
            .field("datasets_database", &self.datasets_database)
            .finish_non_exhaustive()
    }
}

/// The warehouse reads of one tenant: each one sees only the rows of that tenant.
pub(crate) struct MetricRunner {
    client: insight_clickhouse::Client,
    fetch_timeout: Duration,
    scope: QueryScope,
}

impl MetricRunner {
    #[cfg(test)]
    pub(crate) fn for_tests(client: insight_clickhouse::Client, people: People) -> Self {
        Warehouse::for_tests(client, people).of(TenantId::TEST)
    }

    pub(crate) fn scope(&self) -> &QueryScope {
        &self.scope
    }

    fn scoped(&self) -> Result<insight_clickhouse::Scoped<'_>, MetricRunError> {
        Ok(self.client.scoped_to(self.scope.tenant().uuid())?)
    }

    pub(crate) async fn holds_person(&self, person: PersonId) -> Result<bool, MetricRunError> {
        let (database, table) = self.scope.persons();
        let sql = format!(
            "SELECT count() FROM `{database}`.`{table}` WHERE `person_id` = toUUID(?) AND {}",
            self.scope.rows_predicate()
        );
        let counted = self
            .scoped()?
            .query(&sql)?
            .bind(person.to_string())
            .fetch_all::<u64>();
        let found = tokio::time::timeout(self.fetch_timeout, counted)
            .await
            .map_err(|_| MetricRunError::Timeout)??;

        Ok(found.first().is_some_and(|count| *count > 0))
    }

    // SAFETY: reads the metadata of the one relation the caller named and the
    // compiler admitted (`QueryScope::admits`), and answers only its engine.
    /// Refuses a relation without `insight_tenant_id`: no filter can cut it to
    /// the tenant.
    pub(crate) async fn engine_of(
        &self,
        database: Option<&str>,
        table: &str,
    ) -> Result<TableEngine, MetricRunError> {
        let named = database.unwrap_or_default();
        let rows = self
            .scoped()?
            .unfiltered(READ_RELATION)
            .bind(named)
            .bind(named)
            .bind(table)
            .fetch_all::<RelationRow>();
        let found = tokio::time::timeout(self.fetch_timeout, rows)
            .await
            .map_err(|_| MetricRunError::Timeout)??;

        let Some(relation) = found.first() else {
            return Ok(TableEngine::Other);
        };
        if relation.tenant_columns == 0 {
            let qualified = database.map_or_else(
                || table.to_owned(),
                |database| format!("{database}.{table}"),
            );
            return Err(MetricRunError::Untenanted(qualified));
        }

        Ok(TableEngine::parse(&relation.engine))
    }

    // SAFETY: as `engine_of`, one relation the caller admitted before.
    pub(crate) async fn table_uuid(
        &self,
        database: Option<&str>,
        table: &str,
    ) -> Result<Option<String>, MetricRunError> {
        let database = database.unwrap_or_default();
        let rows = self
            .scoped()?
            .unfiltered(READ_UUID)
            .bind(database)
            .bind(database)
            .bind(table)
            .fetch_all::<UuidRow>();
        let found = tokio::time::timeout(self.fetch_timeout, rows)
            .await
            .map_err(|_| MetricRunError::Timeout)??;

        Ok(found.into_iter().next().map(|row| row.uuid))
    }

    pub(crate) async fn page(
        &self,
        sql: &str,
        binds: &[FilterBind],
    ) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, MetricRunError> {
        let bytes = self.fetch(sql, binds).await?;
        let parsed: ClickHouseJsonResult = serde_json::from_slice(&bytes)?;

        Ok(parsed.data)
    }

    pub(crate) async fn undated(
        &self,
        query: &UndatedQuery,
    ) -> Result<UndatedCount, MetricRunError> {
        let bytes = self.fetch(&query.sql, &query.binds).await?;

        Ok(UndatedCount::parse(&bytes)?)
    }

    pub(crate) async fn run(&self, compiled: &CompiledQuery) -> Result<RunResult, MetricRunError> {
        let bytes = self.fetch(&compiled.sql, &compiled.binds).await?;

        let parsed: ClickHouseJsonResult = serde_json::from_slice(&bytes)?;
        let columns: Vec<String> = parsed
            .meta
            .into_iter()
            .map(|column| column.name)
            .filter(|name| name != CUT_COLUMN)
            .collect();
        let mut reached_limit = compiled.unfilled;
        let rows = parsed
            .data
            .into_iter()
            .map(|mut row| {
                reached_limit |= row.remove(CUT_COLUMN).is_some_and(|cut| cut == 1);
                columns
                    .iter()
                    .map(|name| {
                        let value = row.remove(name).unwrap_or(serde_json::Value::Null);
                        match compiled.column_types.get(name) {
                            Some(field_type) => coerce_value(value, *field_type),
                            None => value,
                        }
                    })
                    .collect()
            })
            .collect();

        Ok(RunResult {
            columns,
            rows,
            percents: compiled.percents.clone(),
            units: compiled.units.clone(),
            undated: None,
            clock: None,
            periods: None,
            reached_limit,
        })
    }

    async fn fetch(&self, sql: &str, binds: &[FilterBind]) -> Result<Vec<u8>, MetricRunError> {
        // INVARIANT: a bucketed run fills the buckets of each series apart only with this setting.
        let mut query = self
            .scoped()?
            .query(sql)?
            .with_setting(FILL_BY_SORTING_PREFIX, "1")?;
        for bind in binds {
            query = bind.bind_onto(query);
        }
        let mut cursor = query.fetch_bytes("JSON")?;

        let fetch = async {
            let mut bytes = Vec::new();
            while let Some(chunk) = cursor.next().await? {
                let next_len = bytes.len().saturating_add(chunk.len());
                if next_len > MAX_RESULT_BYTES {
                    return Err(MetricRunError::ResultTooLarge);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok::<_, MetricRunError>(bytes)
        };

        tokio::time::timeout(self.fetch_timeout, fetch)
            .await
            .map_err(|_| MetricRunError::Timeout)?
    }
}

impl fmt::Debug for MetricRunner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MetricRunner")
            .field("fetch_timeout", &self.fetch_timeout)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Error)]
pub(crate) enum MetricRunError {
    #[error("metric query timed out")]
    Timeout,
    #[error("metric query result exceeded the size limit")]
    ResultTooLarge,
    #[error(transparent)]
    ClickHouse(clickhouse::error::Error),
    #[error(transparent)]
    InvalidResponse(#[from] serde_json::Error),
    #[error("metric query was refused by the tenant scope: {0}")]
    Scope(String),
    #[error("table `{0}` has no `insight_tenant_id` column, so a metric cannot read it")]
    Untenanted(String),
}

impl From<insight_clickhouse::Error> for MetricRunError {
    fn from(error: insight_clickhouse::Error) -> Self {
        match error {
            insight_clickhouse::Error::Clickhouse(error) => error.into(),
            insight_clickhouse::Error::Timeout => Self::Timeout,
            error @ (insight_clickhouse::Error::InvalidQuery(_)
            | insight_clickhouse::Error::Topology(_)) => Self::Scope(error.to_string()),
        }
    }
}

impl From<clickhouse::error::Error> for MetricRunError {
    fn from(error: clickhouse::error::Error) -> Self {
        match error {
            clickhouse::error::Error::TimedOut => Self::Timeout,
            error => Self::ClickHouse(error),
        }
    }
}
