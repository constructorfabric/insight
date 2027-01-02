use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{DateTime, Utc};
use insight_clickhouse::{MissingRelation, Scoped, ScopedQuery};
use serde::Deserialize;

use super::model::{
    AppliedSchedule, ConnectorSummary, InstanceKey, LastSync, LedgerFacts, RunOutcome, RunResult,
    SyncStatus,
};
use super::name::SourceId;

const TABLE: &str = "ingestion_history.sync_events";
const REMOVALS_TABLE: &str = "ingestion_history.connector_removals";

const SYNC_COMPLETED: &str = "sync.completed";
const CONNECTOR_CONFIGURED: &str = "connector.configured";
const CONNECTOR_CHECK_FAILED: &str = "connector.check_failed";
const SWEEP_COMPLETED: &str = "sweep.completed";

pub(crate) const HISTORY_WINDOW: u32 = 50;

const SYNC_ROW_LIMIT: u32 = 500;

const REMOVAL_ROW_LIMIT: u32 = 500;

const INTERVAL_SAMPLE: u32 = 20;

const MIN_GAPS_FOR_INTERVAL: u64 = 2;

/// INVARIANT: the timestamp is aliased `sealed_at`, never `ts`. An alias that
/// shadows its own source column is read by every other expression in the same
/// SELECT — including the aggregate that needs the column — and ClickHouse
/// answers `ILLEGAL_AGGREGATION` rather than a wrong number. The guard test
/// below fails if a future edit reintroduces the shadow.
static SEALED_TICK_SQL: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT tick_id, ts AS sealed_at FROM {TABLE} \
         WHERE event = '{SWEEP_COMPLETED}' ORDER BY ts DESC LIMIT 1"
    )
});

/// `arrayDifference` over the sorted stamps yields the gaps with a leading
/// zero, which the filter drops along with any two seals inside the same
/// millisecond.
static READ_INTERVAL_SQL: LazyLock<String> = LazyLock::new(|| {
    // SAFETY: `median` of an empty array is NaN, and `toUInt64(NaN)` is
    // CANNOT_CONVERT_TYPE — a 500 on every install whose ledger is empty, which
    // is every install before its first sweep. `ifNull` does not catch it: NaN
    // is a value, not a null. So the length is checked before the median is
    // taken, and the gap count is reported separately for the caller to judge.
    format!(
        "SELECT toUInt64(if(length(gap_list) > 0, arrayReduce('median', gap_list), 0)) \
             AS interval_ms, \
           toUInt64(length(gap_list)) AS gaps \
         FROM (SELECT arrayFilter(x -> x > 0, \
                        arrayDifference(arraySort(groupArray(seal_ms)))) AS gap_list \
               FROM (SELECT toUnixTimestamp64Milli(ts) AS seal_ms FROM {TABLE} \
                     WHERE event = '{SWEEP_COMPLETED}' ORDER BY ts DESC LIMIT ?))"
    )
});

const PLACEMENT_TS: &str = "coalesce(job_updated_at, ts)";

const NUMERIC_JOB_ID: &str = "toUInt64OrZero(job_id)";

const INGEST_TS: &str = "ts";

static ROW_ORDER: LazyLock<String> = LazyLock::new(|| {
    let terminal = SyncStatus::TERMINAL
        .iter()
        .map(|status| format!("'{}'", status.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let terminal_first = format!("status IN ({terminal})");
    format!("({PLACEMENT_TS}, {NUMERIC_JOB_ID}, {terminal_first}, {INGEST_TS})")
});

/// INVARIANT: resolved as a single tuple, never column by column. `argMax`
/// ignores rows whose value argument is NULL, so six independent `argMax`
/// calls answer from six independently-chosen rows — one column taken from
/// the newest job and another from an older one whose value happened not to
/// be NULL, producing a row that never existed.
const SYNC_COLUMNS: &str = "job_id, status, started_at, job_updated_at, \
     duration_ms, records_reported";

const UNPACK_WINNER: &str = "winner.1 AS resolved_job_id, \
     winner.2 AS resolved_status, winner.3 AS resolved_started_at, \
     winner.4 AS resolved_job_updated_at, winner.5 AS resolved_duration_ms, \
     winner.6 AS resolved_records_reported";

const INSTANCE_COLUMNS: &str = "connector, insight_tenant_id, source_id";

static LAST_SYNC_SQL: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT {INSTANCE_COLUMNS}, {UNPACK_WINNER} \
         FROM (SELECT {INSTANCE_COLUMNS}, argMax(tuple({SYNC_COLUMNS}), ord) AS winner \
               FROM (SELECT {INSTANCE_COLUMNS}, {SYNC_COLUMNS}, {order} AS ord \
                     FROM {TABLE} WHERE event = '{SYNC_COMPLETED}') \
               GROUP BY {INSTANCE_COLUMNS} \
               ORDER BY {INSTANCE_COLUMNS} LIMIT ?)",
        order = *ROW_ORDER
    )
});

static LAST_FINISHED_SQL: LazyLock<String> = LazyLock::new(|| {
    let finished = SyncStatus::FINISHED
        .iter()
        .map(|status| format!("'{}'", status.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "SELECT {INSTANCE_COLUMNS}, argMax(status, ord) AS finished_status \
         FROM (SELECT {INSTANCE_COLUMNS}, status, {order} AS ord \
               FROM {TABLE} WHERE event = '{SYNC_COMPLETED}' AND status IN ({finished}) \
                 AND has(?, (connector, source_id))) \
         GROUP BY {INSTANCE_COLUMNS}",
        order = *ROW_ORDER
    )
});

static CONFIGURED_SET_SQL: LazyLock<String> = LazyLock::new(|| configured_set_sql(""));

static CONFIGURED_INSTANCES_SQL: LazyLock<String> =
    LazyLock::new(|| configured_set_sql(" AND has(?, (connector, source_id))"));

fn configured_set_sql(scope: &str) -> String {
    format!(
        "SELECT DISTINCT {INSTANCE_COLUMNS}, schedules, schedule_timezone, schedule_origin, schedule_suspended \
         FROM {TABLE} \
         WHERE event = '{CONNECTOR_CONFIGURED}' AND tick_id = ?{scope}"
    )
}

static REMOVED_SQL: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT {INSTANCE_COLUMNS} FROM {REMOVALS_TABLE} FINAL \
         WHERE removed ORDER BY removed_at DESC LIMIT ?"
    )
});

static RUN_RESULTS_SQL: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT {INSTANCE_COLUMNS}, secret_revision, latest.1 AS result_event, \
           latest.2 AS result_reason \
         FROM (SELECT {INSTANCE_COLUMNS}, secret_revision, \
                      argMax(tuple(event, reason), ts) AS latest \
               FROM {TABLE} \
               WHERE event IN ('{CONNECTOR_CONFIGURED}', '{CONNECTOR_CHECK_FAILED}') \
                 AND has(?, secret_revision) \
               GROUP BY {INSTANCE_COLUMNS}, secret_revision)"
    )
});

static SYNC_HISTORY_SQL: LazyLock<String> = LazyLock::new(|| sync_history(""));

static INSTANCE_HISTORY_SQL: LazyLock<String> =
    LazyLock::new(|| sync_history(" AND source_id = ?"));

fn sync_history(scope: &str) -> String {
    format!(
        "SELECT {UNPACK_WINNER} \
         FROM (SELECT argMax(tuple({SYNC_COLUMNS}), ord) AS winner, \
                      max(ord) AS newest \
               FROM (SELECT {SYNC_COLUMNS}, {order} AS ord \
                     FROM {TABLE} \
                     WHERE event = '{SYNC_COMPLETED}' AND connector = ?{scope}) \
               GROUP BY job_id) \
         ORDER BY newest DESC LIMIT ?",
        order = *ROW_ORDER
    )
}

#[derive(Debug, Deserialize, clickhouse::Row)]
struct SealedTickRow {
    tick_id: String,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    sealed_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, clickhouse::Row)]
struct IntervalRow {
    interval_ms: u64,
    gaps: u64,
}

/// INVARIANT: every `Nullable` column is `Option` here. A non-`Option` field
/// against a nullable column is rejected while decoding the row, which yields a
/// 500 — and only once rows exist, so an empty ledger hides it completely.
#[derive(Debug, Deserialize, clickhouse::Row)]
struct SyncRow {
    connector: String,
    insight_tenant_id: String,
    source_id: String,
    #[serde(rename = "resolved_job_id")]
    job_id: String,
    #[serde(rename = "resolved_status")]
    status: String,
    #[serde(
        rename = "resolved_started_at",
        with = "clickhouse::serde::chrono::datetime64::millis::option"
    )]
    started_at: Option<DateTime<Utc>>,
    #[serde(
        rename = "resolved_job_updated_at",
        with = "clickhouse::serde::chrono::datetime64::millis::option"
    )]
    job_updated_at: Option<DateTime<Utc>>,
    #[serde(rename = "resolved_duration_ms")]
    duration_ms: Option<u64>,
    #[serde(rename = "resolved_records_reported")]
    records_reported: Option<u64>,
}

#[derive(Debug, Deserialize, clickhouse::Row)]
struct HistoryRow {
    #[serde(rename = "resolved_job_id")]
    job_id: String,
    #[serde(rename = "resolved_status")]
    status: String,
    #[serde(
        rename = "resolved_started_at",
        with = "clickhouse::serde::chrono::datetime64::millis::option"
    )]
    started_at: Option<DateTime<Utc>>,
    #[serde(
        rename = "resolved_job_updated_at",
        with = "clickhouse::serde::chrono::datetime64::millis::option"
    )]
    job_updated_at: Option<DateTime<Utc>>,
    #[serde(rename = "resolved_duration_ms")]
    duration_ms: Option<u64>,
    #[serde(rename = "resolved_records_reported")]
    records_reported: Option<u64>,
}

#[derive(Debug, Deserialize, clickhouse::Row)]
struct RemovedRow {
    connector: String,
    insight_tenant_id: String,
    source_id: String,
}

#[derive(Debug, Deserialize, clickhouse::Row)]
struct FinishedRow {
    connector: String,
    insight_tenant_id: String,
    source_id: String,
    finished_status: String,
}

#[derive(Debug, Deserialize, clickhouse::Row)]
struct ConnectorRow {
    connector: String,
    insight_tenant_id: String,
    source_id: String,
    schedules: Vec<String>,
    schedule_timezone: String,
    schedule_origin: String,
    schedule_suspended: bool,
}

#[derive(Debug, Deserialize, clickhouse::Row)]
struct RunResultRow {
    connector: String,
    insight_tenant_id: String,
    source_id: String,
    secret_revision: String,
    result_event: String,
    result_reason: String,
}

impl RunResultRow {
    fn into_result(self) -> Option<RunResult> {
        let outcome = match self.result_event.as_str() {
            CONNECTOR_CONFIGURED => RunOutcome::Configured,
            CONNECTOR_CHECK_FAILED => RunOutcome::CheckFailed {
                reason: self.result_reason,
            },
            _ => return None,
        };
        Some(RunResult {
            instance: InstanceKey {
                connector: self.connector,
                tenant_id: self.insight_tenant_id,
                source_id: self.source_id,
            },
            revision: self.secret_revision,
            outcome,
        })
    }
}

impl ConnectorRow {
    fn into_entry(self) -> (InstanceKey, Option<AppliedSchedule>) {
        let key = InstanceKey {
            connector: self.connector,
            tenant_id: self.insight_tenant_id,
            source_id: self.source_id,
        };
        let schedule = AppliedSchedule::from_record(
            self.schedules,
            self.schedule_timezone,
            &self.schedule_origin,
            self.schedule_suspended,
        );
        (key, schedule)
    }
}

// SAFETY: the sweep tick and its timing read `sweep.completed` rows unfiltered.
// Those rows carry no tenant, so they hold no connector, sync or schedule. The
// reads still spend the caller's quota, so one tenant cannot spend the others'.
pub(crate) async fn read_health(
    tenant: Scoped<'_>,
) -> Result<LedgerFacts, insight_clickhouse::Error> {
    let sealed = match tenant
        .unfiltered(&SEALED_TICK_SQL)
        .fetch_optional::<SealedTickRow>()
        .await
    {
        Ok(row) => row,
        Err(error) if absent_ledger(&error) => return Ok(LedgerFacts::default()),
        Err(error) => return Err(error.into()),
    };

    let last_syncs = tenant.query(&LAST_SYNC_SQL)?.bind(SYNC_ROW_LIMIT);
    let configured = sealed
        .as_ref()
        .map(|tick| {
            tenant
                .query(&CONFIGURED_SET_SQL)
                .map(|query| query.bind(tick.tick_id.as_str()))
        })
        .transpose()?;
    let removed = async {
        Ok(read_removed(tenant).await.unwrap_or_else(|error| {
            tracing::warn!(%error, "Read of the connector removals failed. The answer can name removed connectors.");
            HashSet::new()
        }))
    };
    let (interval, syncs, configured, removed) = tokio::try_join!(
        tenant
            .unfiltered(&READ_INTERVAL_SQL)
            .bind(INTERVAL_SAMPLE)
            .fetch_one::<IntervalRow>(),
        last_syncs.fetch_all::<SyncRow>(),
        configured_set(configured),
        removed,
    )?;

    let has_history = sealed.is_some() || !syncs.is_empty();
    let mut summaries = merge(syncs, configured);
    for summary in &mut summaries {
        summary.configured &= !removed.contains(&summary.instance);
    }
    Ok(LedgerFacts {
        sealed_at: sealed.map(|tick| tick.sealed_at),
        typical_read_interval_ms: (interval.gaps >= MIN_GAPS_FOR_INTERVAL)
            .then_some(interval.interval_ms),
        has_history,
        summaries,
        removed,
    })
}

async fn read_removed(
    tenant: Scoped<'_>,
) -> Result<HashSet<InstanceKey>, insight_clickhouse::Error> {
    let rows = match tenant
        .query(&REMOVED_SQL)?
        .bind(REMOVAL_ROW_LIMIT)
        .fetch_all::<RemovedRow>()
        .await
    {
        Ok(rows) => rows,
        Err(error) if absent_ledger(&error) => return Ok(HashSet::new()),
        Err(error) => return Err(error.into()),
    };
    Ok(rows
        .into_iter()
        .map(|row| InstanceKey {
            connector: row.connector,
            tenant_id: row.insight_tenant_id,
            source_id: row.source_id,
        })
        .collect())
}

pub(crate) async fn read_configured(
    tenant: Scoped<'_>,
    instances: &[(&str, &str)],
) -> Result<Vec<ConnectorSummary>, insight_clickhouse::Error> {
    if instances.is_empty() {
        return Ok(Vec::new());
    }
    let sealed = match tenant
        .unfiltered(&SEALED_TICK_SQL)
        .fetch_optional::<SealedTickRow>()
        .await
    {
        Ok(row) => row,
        Err(error) if absent_ledger(&error) => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let query = sealed
        .map(|tick| {
            tenant
                .query(&CONFIGURED_INSTANCES_SQL)
                .map(|query| query.bind(tick.tick_id).bind(instances))
        })
        .transpose()?;
    Ok(merge(Vec::new(), configured_set(query).await?))
}

async fn configured_set(
    query: Option<ScopedQuery>,
) -> Result<HashMap<InstanceKey, Option<AppliedSchedule>>, clickhouse::error::Error> {
    let Some(query) = query else {
        return Ok(HashMap::new());
    };
    let rows = query.fetch_all::<ConnectorRow>().await?;
    Ok(rows.into_iter().map(ConnectorRow::into_entry).collect())
}

pub(crate) async fn read_results(
    tenant: Scoped<'_>,
    revisions: &[&str],
) -> Result<Vec<RunResult>, insight_clickhouse::Error> {
    if revisions.is_empty() {
        return Ok(Vec::new());
    }
    let rows = match tenant
        .query(&RUN_RESULTS_SQL)?
        .bind(revisions)
        .fetch_all::<RunResultRow>()
        .await
    {
        Ok(rows) => rows,
        Err(error) if absent_ledger(&error) => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    Ok(rows
        .into_iter()
        .filter_map(RunResultRow::into_result)
        .collect())
}

pub(crate) async fn read_finished(
    tenant: Scoped<'_>,
    instances: &[(&str, &str)],
) -> Result<HashMap<InstanceKey, SyncStatus>, insight_clickhouse::Error> {
    if instances.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = match tenant
        .query(&LAST_FINISHED_SQL)?
        .bind(instances)
        .fetch_all::<FinishedRow>()
        .await
    {
        Ok(rows) => rows,
        Err(error) if absent_ledger(&error) => return Ok(HashMap::new()),
        Err(error) => return Err(error.into()),
    };
    Ok(rows
        .into_iter()
        .map(|row| {
            let key = InstanceKey {
                connector: row.connector,
                tenant_id: row.insight_tenant_id,
                source_id: row.source_id,
            };
            (key, SyncStatus::parse(&row.finished_status))
        })
        .collect())
}

pub(crate) async fn read_syncs(
    tenant: Scoped<'_>,
    connector: &str,
    source: Option<&SourceId>,
) -> Result<Vec<LastSync>, insight_clickhouse::Error> {
    let query = match source {
        Some(source) => tenant
            .query(&INSTANCE_HISTORY_SQL)?
            .bind(connector)
            .bind(source.as_str()),
        None => tenant.query(&SYNC_HISTORY_SQL)?.bind(connector),
    };
    let rows = match query.bind(HISTORY_WINDOW).fetch_all::<HistoryRow>().await {
        Ok(rows) => rows,
        Err(error) if absent_ledger(&error) => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    Ok(rows.into_iter().map(HistoryRow::into_sync).collect())
}

impl HistoryRow {
    fn into_sync(self) -> LastSync {
        LastSync {
            job_id: self.job_id,
            status: SyncStatus::parse(&self.status),
            started_at: self.started_at,
            job_updated_at: self.job_updated_at,
            duration_ms: self.duration_ms,
            records_reported: self.records_reported,
        }
    }
}

fn merge(
    syncs: Vec<SyncRow>,
    mut configured: HashMap<InstanceKey, Option<AppliedSchedule>>,
) -> Vec<ConnectorSummary> {
    let mut by_instance: HashMap<InstanceKey, Option<LastSync>> = configured
        .keys()
        .map(|instance| (instance.clone(), None))
        .collect();

    for row in syncs {
        let sync = LastSync {
            job_id: row.job_id,
            status: SyncStatus::parse(&row.status),
            started_at: row.started_at,
            job_updated_at: row.job_updated_at,
            duration_ms: row.duration_ms,
            records_reported: row.records_reported,
        };
        let key = InstanceKey {
            connector: row.connector,
            tenant_id: row.insight_tenant_id,
            source_id: row.source_id,
        };
        by_instance.insert(key, Some(sync));
    }

    by_instance
        .into_iter()
        .map(|(instance, last_sync)| {
            let recorded = configured.remove(&instance);
            ConnectorSummary {
                configured: recorded.is_some(),
                schedule: recorded.flatten(),
                instance,
                last_sync,
            }
        })
        .collect()
}

pub(super) fn absent_ledger(error: &clickhouse::error::Error) -> bool {
    let clickhouse::error::Error::BadResponse(payload) = error else {
        return false;
    };
    MissingRelation::from_message(payload).is_some()
}

#[cfg(test)]
mod quota {
    use insight_clickhouse::test_support::Capture;
    use uuid::Uuid;

    use super::read_health;

    #[tokio::test]
    async fn every_health_read_spends_the_caller_s_bucket() -> Result<(), Box<dyn std::error::Error>>
    {
        const NO_SEALED_TICK: &[u8] = &[];
        let capture = Capture::answering(NO_SEALED_TICK).await?;
        let ch = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            capture.url(),
            "default",
        ));
        let tenants = [Uuid::from_u128(0x0004_391a), Uuid::from_u128(0x0004_391b)];

        for tenant in tenants {
            let ctx = toolkit_security::SecurityContext::builder()
                .subject_id(Uuid::from_u128(1))
                .subject_tenant_id(tenant)
                .build()?;
            let _ = read_health(ch.scoped(&ctx)?).await;
        }

        let keys: Vec<Option<String>> = capture
            .received()
            .iter()
            .map(|query| query.pair("quota_key").map(str::to_owned))
            .collect();
        let [a, b] = tenants.map(|tenant| Some(tenant.to_string()));
        assert!(
            keys.len() >= 4,
            "every read of both callers is sent: {keys:?}"
        );
        let split = keys
            .iter()
            .position(|key| *key == b)
            .ok_or("the second caller reads")?;
        assert!(keys[..split].iter().all(|key| *key == a), "{keys:?}");
        assert!(keys[split..].iter().all(|key| *key == b), "{keys:?}");
        Ok(())
    }
}

#[cfg(test)]
mod guards {
    use super::*;

    const MIGRATION: &str = include_str!(
        "../../../../../../ingestion/scripts/migrations/20260827000000_connector-sync-history.sql"
    );
    const GRAFANA_VALUES: &str =
        include_str!("../../../../../../../deploy/gitops/system/grafana/values.yaml");
    const SYNC_FAILED_RULE: &str = "uid: insight-connector-sync-failed";

    fn statements() -> [(&'static str, &'static str); 10] {
        [
            ("REMOVED_SQL", REMOVED_SQL.as_str()),
            ("RUN_RESULTS_SQL", RUN_RESULTS_SQL.as_str()),
            ("LAST_FINISHED_SQL", LAST_FINISHED_SQL.as_str()),
            ("SEALED_TICK_SQL", SEALED_TICK_SQL.as_str()),
            ("READ_INTERVAL_SQL", READ_INTERVAL_SQL.as_str()),
            ("LAST_SYNC_SQL", LAST_SYNC_SQL.as_str()),
            ("CONFIGURED_SET_SQL", CONFIGURED_SET_SQL.as_str()),
            (
                "CONFIGURED_INSTANCES_SQL",
                CONFIGURED_INSTANCES_SQL.as_str(),
            ),
            ("SYNC_HISTORY_SQL", SYNC_HISTORY_SQL.as_str()),
            ("INSTANCE_HISTORY_SQL", INSTANCE_HISTORY_SQL.as_str()),
        ]
    }

    fn ledger_columns() -> Vec<String> {
        let body = MIGRATION
            .split_once("CREATE TABLE")
            .and_then(|(_, tail)| tail.split_once('('))
            .map(|(_, tail)| tail)
            .unwrap_or_default();
        body.lines()
            .map(str::trim)
            .take_while(|line| !line.starts_with(')'))
            .filter_map(|line| line.split_whitespace().next())
            .filter(|name| name.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
            .map(str::to_owned)
            .collect()
    }

    fn normalised(sql: &str) -> String {
        sql.to_ascii_lowercase()
            .replace(['`', '"'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn the_column_list_comes_from_the_migration() {
        let columns = ledger_columns();
        for expected in [
            "event_id",
            "ts",
            "tick_id",
            "job_id",
            "connector",
            "insight_tenant_id",
            "source_id",
            "event",
            "schedules",
            "schedule_timezone",
            "schedule_origin",
            "schedule_suspended",
            "secret_revision",
            "reason",
        ] {
            assert!(
                columns.iter().any(|c| c == expected),
                "missing {expected}: {columns:?}"
            );
        }
        assert_eq!(columns.len(), 19, "{columns:?}");
    }

    #[test]
    fn the_summary_groups_by_the_whole_identity() {
        let sql = normalised(&LAST_SYNC_SQL);
        assert!(
            sql.contains("group by connector, insight_tenant_id, source_id"),
            "{sql}"
        );
        let configured = normalised(&CONFIGURED_SET_SQL);
        assert!(
            configured.contains("distinct connector, insight_tenant_id, source_id"),
            "{configured}"
        );
    }

    #[test]
    fn every_read_of_tenant_rows_is_one_the_tenant_scope_can_bind() {
        for (name, sql) in [
            ("LAST_SYNC_SQL", LAST_SYNC_SQL.as_str()),
            ("LAST_FINISHED_SQL", LAST_FINISHED_SQL.as_str()),
            ("REMOVED_SQL", REMOVED_SQL.as_str()),
            ("RUN_RESULTS_SQL", RUN_RESULTS_SQL.as_str()),
            ("CONFIGURED_SET_SQL", CONFIGURED_SET_SQL.as_str()),
            (
                "CONFIGURED_INSTANCES_SQL",
                CONFIGURED_INSTANCES_SQL.as_str(),
            ),
            ("SYNC_HISTORY_SQL", SYNC_HISTORY_SQL.as_str()),
            ("INSTANCE_HISTORY_SQL", INSTANCE_HISTORY_SQL.as_str()),
        ] {
            let checked = insight_clickhouse::check_scoped_read(sql);
            assert!(checked.is_ok(), "{name} cannot be scoped: {checked:?}");
            assert!(
                !normalised(sql).contains("tenant_id = ?"),
                "{name} must take its tenant from the scope, not from a bound value"
            );
        }
    }

    #[test]
    fn no_statement_aliases_a_value_to_a_ledger_column_name() {
        let columns = ledger_columns();
        for (name, sql) in statements() {
            let flat = normalised(sql);
            for column in &columns {
                assert!(
                    !flat.contains(&format!(" as {column}")),
                    "{name} aliases a value to `{column}`, a ledger column",
                );
                assert!(
                    !flat.contains(&format!(") {column}")),
                    "{name} implicitly aliases a value to `{column}`, a ledger column",
                );
            }
        }
    }

    #[test]
    fn the_alias_scan_catches_every_spelling_of_the_shadow() {
        let columns = ledger_columns();
        let shadows = [
            "select max(ts) AS ts from t",
            "select max(ts) AS  ts from t",
            "select max(ts) as ts from t",
            "select max(ts) ts from t",
            "select max(ts)\nAS ts from t",
            "select max(ts) AS\nts from t",
            "select max(ts) AS \"ts\" from t",
        ];
        for shadow in shadows {
            let flat = normalised(shadow);
            let caught = columns.iter().any(|column| {
                flat.contains(&format!(" as {column}")) || flat.contains(&format!(") {column}"))
            });
            assert!(caught, "the guard would miss: {shadow}");
        }

        let innocent = normalised("select ts as sealed_at, x as y from t");
        assert!(
            !columns
                .iter()
                .any(|c| innocent.contains(&format!(" as {c}"))),
            "the guard must not fire on an alias that is not a column name"
        );
    }

    #[test]
    fn configured_siblings_keep_their_own_schedules_through_the_merge() {
        let configured = [
            ("main", "0 5 * * *", "UTC", "annotation", true),
            ("second", "0 17 * * *", "Europe/Berlin", "descriptor", false),
        ]
        .map(|(source, cron, timezone, origin, suspended)| {
            ConnectorRow {
                connector: "example-tracker".to_owned(),
                insight_tenant_id: "example-tenant".to_owned(),
                source_id: source.to_owned(),
                schedules: vec![cron.to_owned()],
                schedule_timezone: timezone.to_owned(),
                schedule_origin: origin.to_owned(),
                schedule_suspended: suspended,
            }
            .into_entry()
        });
        let syncs = ["main", "second"].map(|source| SyncRow {
            connector: "example-tracker".to_owned(),
            insight_tenant_id: "example-tenant".to_owned(),
            source_id: source.to_owned(),
            job_id: "1".to_owned(),
            status: "succeeded".to_owned(),
            started_at: None,
            job_updated_at: None,
            duration_ms: None,
            records_reported: None,
        });

        let summaries = merge(Vec::from(syncs), HashMap::from(configured));

        assert_eq!(summaries.len(), 2);
        for (source, expected) in [
            (
                "main",
                serde_json::json!({"crons": ["0 5 * * *"], "timezone": "UTC", "origin": "annotation", "suspended": true}),
            ),
            (
                "second",
                serde_json::json!({"crons": ["0 17 * * *"], "timezone": "Europe/Berlin", "origin": "descriptor", "suspended": false}),
            ),
        ] {
            let summary = summaries
                .iter()
                .find(|row| row.instance.source_id == source)
                .unwrap_or_else(|| panic!("missing {source}"));
            assert!(summary.configured, "{source}");
            let schedule = serde_json::to_value(&summary.schedule)
                .unwrap_or_else(|error| panic!("serialisable: {error}"));
            assert_eq!(schedule, expected, "{source}");
        }
    }

    #[test]
    fn only_the_configured_instance_carries_its_recorded_schedule() {
        let (key, schedule) = ConnectorRow {
            connector: "example-tracker".to_owned(),
            insight_tenant_id: "example-tenant".to_owned(),
            source_id: "main".to_owned(),
            schedules: vec!["0 22 * * *".to_owned()],
            schedule_timezone: "Europe/Sofia".to_owned(),
            schedule_origin: "annotation".to_owned(),
            schedule_suspended: true,
        }
        .into_entry();
        let syncs = ["main", "removed"].map(|source| SyncRow {
            connector: key.connector.clone(),
            insight_tenant_id: key.tenant_id.clone(),
            source_id: source.to_owned(),
            job_id: "1".to_owned(),
            status: "succeeded".to_owned(),
            started_at: None,
            job_updated_at: None,
            duration_ms: None,
            records_reported: None,
        });
        let summaries = merge(Vec::from(syncs), HashMap::from([(key, schedule)]));

        for summary in summaries {
            let json = serde_json::to_value(super::super::model::ConnectorHealth::from(summary))
                .unwrap_or_else(|error| panic!("serialisable: {error}"));
            if json["source_id"] == "main" {
                assert_eq!(json["schedule"]["crons"], serde_json::json!(["0 22 * * *"]));
                assert_eq!(json["schedule"]["timezone"], "Europe/Sofia");
                assert_eq!(json["schedule"]["origin"], "annotation");
                assert_eq!(json["schedule"]["suspended"], true);
            } else {
                assert_eq!(json["configured"], false);
                assert_eq!(json["schedule"], serde_json::Value::Null);
            }
        }
    }

    #[test]
    fn every_statement_reads_only_the_ledger_or_the_removals() {
        for (name, sql) in statements() {
            for tail in normalised(sql).split("from ").skip(1) {
                assert!(
                    ["(", TABLE, REMOVALS_TABLE]
                        .iter()
                        .any(|relation| tail.starts_with(relation)),
                    "{name} reads something other than the ledger and the removals (`from {}`)",
                    tail.split_whitespace().next().unwrap_or(""),
                );
            }
        }
    }

    #[test]
    fn the_resolution_never_aggregates_a_column_on_its_own() {
        for (name, sql) in [
            ("LAST_SYNC_SQL", LAST_SYNC_SQL.as_str()),
            ("SYNC_HISTORY_SQL", SYNC_HISTORY_SQL.as_str()),
        ] {
            let flat = normalised(sql);
            assert_eq!(
                flat.matches("argmax(").count(),
                1,
                "{name} must resolve one tuple, not one column at a time",
            );
            assert!(flat.contains("argmax(tuple("), "{name}");
        }
    }

    #[test]
    fn the_row_order_is_never_null() {
        let order = normalised(&ROW_ORDER);
        assert!(order.contains("coalesce(job_updated_at, ts)"), "{order}");
        assert!(order.contains("touint64orzero(job_id)"), "{order}");
        assert!(order.contains("status in ("), "{order}");
    }

    #[test]
    fn the_terminal_vocabulary_is_rendered_from_one_source() {
        for status in SyncStatus::TERMINAL {
            assert!(
                ROW_ORDER.contains(status.as_str()),
                "the row order must know {} is terminal",
                status.as_str()
            );
        }
        assert!(
            !ROW_ORDER.contains(SyncStatus::Running.as_str()),
            "a provisional status must not read as terminal"
        );
    }

    #[test]
    fn every_row_returning_read_is_bounded() {
        for (name, sql) in [
            ("SYNC_HISTORY_SQL", SYNC_HISTORY_SQL.as_str()),
            ("LAST_SYNC_SQL", LAST_SYNC_SQL.as_str()),
            ("REMOVED_SQL", REMOVED_SQL.as_str()),
            ("SEALED_TICK_SQL", SEALED_TICK_SQL.as_str()),
            ("READ_INTERVAL_SQL", READ_INTERVAL_SQL.as_str()),
        ] {
            assert!(
                normalised(sql).contains("limit "),
                "{name} can return an unbounded number of rows",
            );
        }
    }

    #[test]
    fn the_sync_failed_alert_picks_the_newest_job_like_the_page() {
        let rule = GRAFANA_VALUES
            .split_once(SYNC_FAILED_RULE)
            .map_or("", |(_, rule)| rule);
        let rule = rule.split_once("- uid: ").map_or(rule, |(body, _)| body);
        let expected = format!("argmax(status, {})", normalised(&ROW_ORDER));
        assert!(
            normalised(rule).contains(&expected),
            "the sync-failed alert must order jobs as {expected}"
        );
    }

    #[test]
    fn the_configured_set_is_bounded_by_its_tick_not_by_a_limit() {
        for sql in [&*CONFIGURED_SET_SQL, &*CONFIGURED_INSTANCES_SQL] {
            let sql = normalised(sql);
            assert!(sql.contains("tick_id = ?"), "{sql}");
            assert!(!sql.contains("limit "), "{sql}");
        }
    }
}
