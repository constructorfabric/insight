#![expect(
    clippy::expect_used,
    reason = "a live-server setup failure should fail the test loudly"
)]

use chrono::{DateTime, Duration, SecondsFormat, Utc};

use super::model::{InstanceKey, LastSync, LedgerFacts, ScheduleOrigin, SyncStatus};
use super::name::SourceId;
use super::read::{absent_ledger, read_finished, read_health, read_syncs};

mod removals;
mod results;
mod schedules;

const URL_VAR: &str = "INTEGRATION_TESTS_CLICKHOUSE_URL";

const MIGRATION: &str = include_str!(
    "../../../../../../ingestion/scripts/migrations/20260827000000_connector-sync-history.sql"
);

const TABLE: &str = "ingestion_history.sync_events";

const TENANT: &str = "00000000-0000-0000-0000-00000004438d";
const SOURCE: &str = "main";

fn caller() -> toolkit_security::SecurityContext {
    toolkit_security::SecurityContext::builder()
        .subject_id(uuid::Uuid::from_u128(1))
        .subject_tenant_id(uuid::Uuid::parse_str(TENANT).expect("a tenant"))
        .build()
        .expect("a security context")
}

async fn health(ch: &insight_clickhouse::Client) -> Result<LedgerFacts, insight_clickhouse::Error> {
    read_health(ch.scoped(&caller())?).await
}

async fn syncs(
    ch: &insight_clickhouse::Client,
    connector: &str,
    source: Option<&SourceId>,
) -> Result<Vec<LastSync>, insight_clickhouse::Error> {
    read_syncs(ch.scoped(&caller())?, connector, source).await
}

fn ago(now: DateTime<Utc>, minutes: i64) -> String {
    (now - Duration::minutes(minutes))
        .to_rfc3339_opts(SecondsFormat::Millis, false)
        .replace('T', " ")
        .replace("+00:00", "")
}

fn client_or_skip() -> Option<insight_clickhouse::Client> {
    let url = std::env::var(URL_VAR).unwrap_or_default();
    if url.is_empty() {
        eprintln!("skipping: {URL_VAR} not set");
        return None;
    }
    let mut config = insight_clickhouse::Config::new(url, "default");
    if let (Ok(user), Ok(password)) = (
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER"),
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD"),
    ) && !user.is_empty()
    {
        config = config.with_auth(user, password);
    }
    Some(insight_clickhouse::Client::new(config))
}

/// The HTTP interface runs one statement per request, so the migration is
/// fanned out the way `lib/ch-exec.sh` fans it out: drop whole-line comments,
/// split on `;`.
async fn apply_migration(ch: &insight_clickhouse::Client, migration: &str) {
    let body: String = migration
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    for statement in body.split(';') {
        if statement.trim().is_empty() {
            continue;
        }
        ch.system_query(statement)
            .execute()
            .await
            .unwrap_or_else(|error| panic!("migration statement failed: {error}\n{statement}"));
    }
}

async fn truncate(ch: &insight_clickhouse::Client) {
    ch.system_query(&format!("TRUNCATE TABLE {TABLE}"))
        .execute()
        .await
        .expect("truncate");
}

struct Row<'a> {
    ts: &'a str,
    tick_id: &'a str,
    job_id: &'a str,
    connector: &'a str,
    tenant_id: &'a str,
    source_id: &'a str,
    event: &'a str,
    status: &'a str,
    started_at: Option<&'a str>,
    job_updated_at: Option<&'a str>,
    duration_ms: Option<u64>,
    records_reported: Option<u64>,
    schedules: &'a [&'a str],
    schedule_timezone: &'a str,
    schedule_origin: &'a str,
    schedule_suspended: bool,
}

impl<'a> Row<'a> {
    fn of_instance(mut self, source_id: &'a str) -> Self {
        self.source_id = source_id;
        self
    }
}

impl Row<'_> {
    fn values(&self) -> String {
        let moment = |value: Option<&str>| match value {
            Some(stamp) => format!("toDateTime64('{stamp}', 3, 'UTC')"),
            None => "NULL".to_owned(),
        };
        let number = |value: Option<u64>| match value {
            Some(count) => count.to_string(),
            None => "NULL".to_owned(),
        };
        let schedules = self
            .schedules
            .iter()
            .map(|cron| format!("'{cron}'"))
            .collect::<Vec<_>>()
            .join(", ");

        format!(
            "(toDateTime64('{}', 3, 'UTC'), '{}', '{}', '{}', '{}', '{}', '{}', '{}', {}, {}, {}, {}, [{}], '{}', '{}', {})",
            self.ts,
            self.tick_id,
            self.job_id,
            self.connector,
            self.tenant_id,
            self.source_id,
            self.event,
            self.status,
            moment(self.started_at),
            moment(self.job_updated_at),
            number(self.duration_ms),
            number(self.records_reported),
            schedules,
            self.schedule_timezone,
            self.schedule_origin,
            self.schedule_suspended,
        )
    }
}

async fn insert(ch: &insight_clickhouse::Client, rows: &[Row<'_>]) {
    let values: Vec<String> = rows.iter().map(Row::values).collect();
    let sql = format!(
        "INSERT INTO {TABLE} (ts, tick_id, job_id, connector, insight_tenant_id, source_id, \
         event, status, started_at, job_updated_at, duration_ms, records_reported, \
         schedules, schedule_timezone, schedule_origin, schedule_suspended) VALUES {}",
        values.join(", ")
    );
    ch.system_query(&sql).execute().await.expect("insert");
}

fn sync<'a>(job_id: &'a str, connector: &'a str, status: &'a str, updated: &'a str) -> Row<'a> {
    Row {
        ts: updated,
        tick_id: "tick-1",
        job_id,
        connector,
        tenant_id: TENANT,
        source_id: SOURCE,
        event: "sync.completed",
        status,
        started_at: Some(updated),
        job_updated_at: Some(updated),
        duration_ms: Some(1_000),
        records_reported: Some(7),
        schedules: &[],
        schedule_timezone: "",
        schedule_origin: "",
        schedule_suspended: false,
    }
}

fn configured<'a>(connector: &'a str, tick_id: &'a str, at: &'a str) -> Row<'a> {
    Row {
        ts: at,
        tick_id,
        job_id: "",
        connector,
        tenant_id: TENANT,
        source_id: SOURCE,
        event: "connector.configured",
        status: "",
        started_at: None,
        job_updated_at: None,
        duration_ms: None,
        records_reported: None,
        schedules: &["0 22 * * *"],
        schedule_timezone: "Europe/Sofia",
        schedule_origin: "annotation",
        schedule_suspended: false,
    }
}

fn seal<'a>(tick_id: &'a str, at: &'a str) -> Row<'a> {
    Row {
        ts: at,
        tick_id,
        job_id: "",
        connector: "",
        tenant_id: "",
        source_id: "",
        event: "sweep.completed",
        status: "",
        started_at: None,
        job_updated_at: None,
        duration_ms: None,
        records_reported: None,
        schedules: &[],
        schedule_timezone: "",
        schedule_origin: "",
        schedule_suspended: false,
    }
}

struct Stamps {
    tick_1: String,
    tick_2: String,
    tick_3: String,
    job_oldest: String,
    job_older: String,
    job_newer: String,
}

impl Stamps {
    fn fresh() -> Self {
        let now = Utc::now();

        Self {
            tick_1: ago(now, 40),
            tick_2: ago(now, 25),
            tick_3: ago(now, 10),
            job_oldest: ago(now, 70),
            job_older: ago(now, 60),
            job_newer: ago(now, 45),
        }
    }
}

#[tokio::test]
#[ignore = "needs a live ClickHouse"]
async fn the_ledger_reads_answer_from_real_rows() {
    let Some(ch) = client_or_skip() else { return };
    let _guard = crate::test_support::SYNC_EVENTS_LOCK.lock().await;
    ch.system_query("CREATE DATABASE IF NOT EXISTS ingestion_history")
        .execute()
        .await
        .expect("create sync history database");
    apply_migration(&ch, MIGRATION).await;

    let at = Stamps::fresh();

    schedules::a_configured_row_before_the_schedule_migration_reads_as_unknown(&ch, &at).await;

    truncate(&ch).await;
    schedules::configured_siblings_keep_their_own_schedules(&ch, &at).await;

    truncate(&ch).await;
    schedules::the_newest_sealed_tick_supplies_the_schedule(&ch, &at).await;

    an_empty_ledger_says_so(&ch).await;
    a_sealed_empty_sweep_still_counts_as_history(&ch, &at).await;
    truncate(&ch).await;
    rows_cross_into_options(&ch, &at).await;
    two_rows_for_one_job_resolve_to_the_newer(&ch, &at).await;
    a_dropped_connector_stops_reading_configured(&ch, &at).await;
    one_connectors_window_is_newest_first(&ch).await;

    truncate(&ch).await;
    two_instances_of_one_connector_resolve_separately(&ch, &at).await;

    truncate(&ch).await;
    empty_schedule_values_read_as_absent(&ch, &at).await;

    truncate(&ch).await;
    the_resolution_survives_every_way_it_used_to_be_wrong(&ch, &at).await;

    truncate(&ch).await;
    the_configured_read_of_one_instance_answers_only_that_instance(&ch, &at).await;
}

async fn the_configured_read_of_one_instance_answers_only_that_instance(
    ch: &insight_clickhouse::Client,
    at: &Stamps,
) {
    insert(
        ch,
        &[
            seal("tick-3", &at.tick_3),
            configured("alpha", "tick-3", &at.tick_3),
            configured("alpha", "tick-3", &at.tick_3).of_instance("second"),
            configured("bravo", "tick-3", &at.tick_3),
            Row {
                tenant_id: "00000000-0000-0000-0000-00000004438e",
                ..configured("alpha", "tick-3", &at.tick_3)
            },
        ],
    )
    .await;

    let scoped = ch.scoped(&caller()).expect("scope");
    let rows = super::read::read_configured(scoped, &[("alpha", SOURCE)])
        .await
        .expect("read");

    let read: Vec<(&str, &str, &str, bool)> = rows
        .iter()
        .map(|row| {
            let instance = &row.instance;
            (
                instance.connector.as_str(),
                instance.tenant_id.as_str(),
                instance.source_id.as_str(),
                row.configured,
            )
        })
        .collect();
    assert_eq!(read, [("alpha", TENANT, SOURCE, true)]);
}

async fn the_resolution_survives_every_way_it_used_to_be_wrong(
    ch: &insight_clickhouse::Client,
    at: &Stamps,
) {
    insert(
        ch,
        &[
            sync("9", "numeric", "succeeded", &at.job_older),
            Row {
                ts: &at.tick_1,
                ..sync("10", "numeric", "running", &at.job_older)
            },
            Row {
                ts: &at.tick_1,
                records_reported: Some(0),
                ..sync("10", "numeric", "failed", &at.job_older)
            },
            sync("1", "unplaced", "succeeded", &at.job_older),
            Row {
                ts: &at.tick_3,
                job_updated_at: None,
                ..sync("2", "unplaced", "failed", &at.job_newer)
            },
        ],
    )
    .await;

    let facts = health(ch).await.expect("read");

    let numeric = summary_for(&facts.summaries, "numeric");
    let resolved = numeric.last_sync.as_ref().expect("numeric has synced");
    assert_eq!(
        resolved.job_id, "10",
        "job ids are numbers: compared as text, `9` outranks `10`"
    );
    assert_eq!(
        resolved.status,
        SyncStatus::Failed,
        "a terminal row outranks a provisional one written in the same millisecond"
    );
    assert_eq!(
        resolved.records_reported,
        Some(0),
        "the terminal row's own reported zero, not the provisional row's absence"
    );

    let unplaced = summary_for(&facts.summaries, "unplaced");
    let resolved = unplaced.last_sync.as_ref().expect("unplaced has synced");
    assert_eq!(
        resolved.job_id, "2",
        "a job with no update stamp must not hand the answer to an older one"
    );
    assert!(
        resolved.job_updated_at.is_none(),
        "the resolved row must be one real row, not a mix of two: job 2 has no \
         update stamp, so this must be absent rather than job 1's stamp"
    );
    assert_eq!(resolved.status, SyncStatus::Failed);
}

async fn a_sealed_empty_sweep_still_counts_as_history(
    ch: &insight_clickhouse::Client,
    at: &Stamps,
) {
    truncate(ch).await;
    insert(ch, &[seal("tick-empty", &at.tick_1)]).await;

    let facts = health(ch).await.expect("read");
    assert!(
        facts.has_history,
        "a sealed tick is recorded history even with no connector in it"
    );
    assert!(facts.sealed_at.is_some());
    assert!(facts.summaries.is_empty());
}

async fn an_empty_ledger_says_so(ch: &insight_clickhouse::Client) {
    truncate(ch).await;
    let empty = health(ch).await.expect("empty ledger must not error");
    assert!(!empty.has_history, "nothing recorded means no history");
    assert!(empty.sealed_at.is_none());
    assert!(empty.summaries.is_empty());
    assert!(
        empty.typical_read_interval_ms.is_none(),
        "no ticks means no measured interval, not a zero"
    );
}

async fn rows_cross_into_options(ch: &insight_clickhouse::Client, at: &Stamps) {
    insert(
        ch,
        &[
            sync("1", "alpha", "succeeded", &at.job_older),
            Row {
                started_at: None,
                duration_ms: None,
                records_reported: None,
                ..sync("2", "alpha", "running", &at.job_newer)
            },
            sync("3", "bravo", "failed", &at.job_oldest),
            Row {
                schedule_suspended: true,
                ..configured("alpha", "tick-1", &at.tick_1)
            },
            configured("bravo", "tick-1", &at.tick_1),
            seal("tick-1", &at.tick_1),
        ],
    )
    .await;

    let facts = health(ch).await.expect("rows must not break the read");
    assert!(facts.has_history);
    assert!(facts.sealed_at.is_some(), "the sealed tick dates the facts");
    assert_eq!(facts.summaries.len(), 2, "one row per connector");

    let alpha = summary_for(&facts.summaries, "alpha");
    let alpha_sync = alpha.last_sync.as_ref().expect("alpha has synced");
    assert_eq!(alpha_sync.job_id, "2", "the newest job wins");
    assert_eq!(alpha_sync.status, SyncStatus::Running);
    assert!(
        alpha_sync.started_at.is_none(),
        "a job not started has no start, not the epoch"
    );
    assert!(alpha_sync.duration_ms.is_none());
    assert!(alpha_sync.records_reported.is_none());
    assert!(alpha.configured);
    let schedule = alpha.schedule.as_ref().expect("alpha has a schedule");
    assert_eq!(schedule.crons, ["0 22 * * *"]);
    assert_eq!(schedule.timezone.as_deref(), Some("Europe/Sofia"));
    assert!(matches!(schedule.origin, Some(ScheduleOrigin::Annotation)));
    assert!(schedule.suspended);

    assert_eq!(
        facts.summaries[0].instance.connector, "bravo",
        "a failed sync outranks a running one"
    );
}

async fn empty_schedule_values_read_as_absent(ch: &insight_clickhouse::Client, at: &Stamps) {
    insert(
        ch,
        &[
            Row {
                schedules: &[],
                ..configured("empty-schedule", "tick-3", &at.tick_3)
            },
            Row {
                schedule_timezone: "",
                ..configured("empty-timezone", "tick-3", &at.tick_3)
            },
            Row {
                schedule_origin: "",
                ..configured("empty-origin", "tick-3", &at.tick_3)
            },
            seal("tick-3", &at.tick_3),
        ],
    )
    .await;

    let facts = health(ch).await.expect("read");
    let empty = summary_for(&facts.summaries, "empty-schedule");
    assert!(empty.configured);
    assert!(empty.schedule.is_none(), "no crons means no schedule");

    let timezone = summary_for(&facts.summaries, "empty-timezone")
        .schedule
        .as_ref()
        .expect("a schedule without a timezone");
    assert!(timezone.timezone.is_none(), "an empty timezone is absent");
    assert!(matches!(timezone.origin, Some(ScheduleOrigin::Annotation)));

    let origin = summary_for(&facts.summaries, "empty-origin")
        .schedule
        .as_ref()
        .expect("a schedule without an origin");
    assert!(origin.origin.is_none(), "an empty origin is absent");
    assert_eq!(origin.timezone.as_deref(), Some("Europe/Sofia"));
}

async fn two_rows_for_one_job_resolve_to_the_newer(ch: &insight_clickhouse::Client, at: &Stamps) {
    insert(
        ch,
        &[Row {
            ts: &at.tick_2,
            tick_id: "tick-2",
            records_reported: Some(0),
            ..sync("2", "alpha", "failed", &at.job_newer)
        }],
    )
    .await;

    let facts = health(ch).await.expect("read");
    let alpha = summary_for(&facts.summaries, "alpha");
    let alpha_sync = alpha.last_sync.as_ref().expect("alpha has synced");
    assert_eq!(
        alpha_sync.status,
        SyncStatus::Failed,
        "the newest row of a job is its account, not the first one seen"
    );
    assert_eq!(
        alpha_sync.records_reported,
        Some(0),
        "a reported zero is a measurement"
    );
}

async fn a_dropped_connector_stops_reading_configured(
    ch: &insight_clickhouse::Client,
    at: &Stamps,
) {
    insert(
        ch,
        &[
            seal("tick-2", &at.tick_2),
            configured("alpha", "tick-3", &at.tick_3),
            seal("tick-3", &at.tick_3),
        ],
    )
    .await;

    let facts = health(ch).await.expect("read");
    let bravo = summary_for(&facts.summaries, "bravo");
    assert!(
        !bravo.configured,
        "dropped from the snapshot means no longer configured"
    );
    assert_eq!(
        facts
            .summaries
            .last()
            .map(|row| row.instance.connector.as_str()),
        Some("bravo"),
        "a removed connector sorts last, not first"
    );
    assert_eq!(
        facts.typical_read_interval_ms,
        Some(15 * 60 * 1_000),
        "three seals fifteen minutes apart make the measured interval fifteen \
         minutes — measured, not read from a chart value"
    );
}

async fn one_connectors_window_is_newest_first(ch: &insight_clickhouse::Client) {
    let history = syncs(ch, "alpha", None).await.expect("history");
    assert_eq!(history.len(), 2, "one row per job, not per recorded row");
    assert_eq!(history[0].job_id, "2", "newest first");
    assert_eq!(history[1].job_id, "1");

    let missing = syncs(ch, "nobody", None).await.expect("no such connector");
    assert!(
        missing.is_empty(),
        "an unknown connector is empty, not an error"
    );
}

async fn two_instances_of_one_connector_resolve_separately(
    ch: &insight_clickhouse::Client,
    at: &Stamps,
) {
    insert(
        ch,
        &[
            configured("charlie", "tick-3", &at.tick_3),
            configured("charlie", "tick-3", &at.tick_3).of_instance("second"),
            sync("10", "charlie", "succeeded", &at.job_older),
            sync("11", "charlie", "failed", &at.job_newer).of_instance("second"),
        ],
    )
    .await;

    let facts = health(ch).await.expect("read");
    let rows: Vec<&super::model::ConnectorSummary> = facts
        .summaries
        .iter()
        .filter(|row| row.instance.connector == "charlie")
        .collect();

    assert_eq!(rows.len(), 2, "one row per installation, not one per name");
    let failing = rows
        .iter()
        .find(|row| row.instance.source_id == "second")
        .expect("the second installation");
    let healthy = rows
        .iter()
        .find(|row| row.instance.source_id == SOURCE)
        .expect("the first installation");
    assert_eq!(
        failing.last_sync.as_ref().expect("synced").status,
        SyncStatus::Failed,
    );
    assert_eq!(
        healthy.last_sync.as_ref().expect("synced").status,
        SyncStatus::Succeeded,
        "the newer sibling's failure must not stand for both",
    );

    let second = SourceId::parse("second").expect("a source");
    let scoped = syncs(ch, "charlie", Some(&second))
        .await
        .expect("scoped history");
    assert_eq!(
        scoped
            .iter()
            .map(|row| row.job_id.as_str())
            .collect::<Vec<_>>(),
        ["11"],
        "a window asked for one installation holds only its jobs"
    );

    let whole = syncs(ch, "charlie", None).await.expect("history");
    assert_eq!(whole.len(), 2, "and the unscoped window spans both");
}

fn summary_for<'a>(
    summaries: &'a [super::model::ConnectorSummary],
    connector: &str,
) -> &'a super::model::ConnectorSummary {
    summaries
        .iter()
        .find(|row| row.instance.connector == connector)
        .unwrap_or_else(|| panic!("no summary for {connector}"))
}

#[tokio::test]
#[ignore = "needs a live ClickHouse"]
async fn a_missing_relation_is_recognised_by_its_real_error() {
    let Some(ch) = client_or_skip() else { return };

    let error = ch
        .system_query("SELECT 1 FROM ingestion_history.no_such_table")
        .fetch_all::<u8>()
        .await
        .expect_err("reading a table that is not there must fail");

    assert!(
        absent_ledger(&error),
        "the absent-relation classifier must recognise what ClickHouse \
         actually says, not what it was assumed to say: {error}"
    );
}

#[tokio::test]
#[ignore = "needs a live ClickHouse"]
async fn a_running_or_cancelled_sync_leaves_the_latest_finished_one_as_the_last_word() {
    let Some(ch) = client_or_skip() else { return };
    let _guard = crate::test_support::SYNC_EVENTS_LOCK.lock().await;
    ch.system_query("CREATE DATABASE IF NOT EXISTS ingestion_history")
        .execute()
        .await
        .expect("create sync history database");
    apply_migration(&ch, MIGRATION).await;
    truncate(&ch).await;
    let now = Utc::now();
    let (failed_at, newer, newest) = (ago(now, 30), ago(now, 20), ago(now, 10));
    insert(
        &ch,
        &[
            sync("101", "github", "failed", &failed_at),
            sync("102", "github", "running", &newer),
            sync("103", "github", "cancelled", &newest),
            sync("201", "zoom", "succeeded", &failed_at),
            sync("202", "zoom", "incomplete", &newer),
            sync("301", "jira", "running", &newest),
        ],
    )
    .await;

    let instances = [("github", SOURCE), ("zoom", SOURCE), ("jira", SOURCE)];
    let finished = read_finished(ch.scoped(&caller()).expect("scope"), &instances)
        .await
        .expect("read finished syncs");

    let mut seen: Vec<(&str, SyncStatus)> = finished
        .iter()
        .map(|(key, status)| (key.connector.as_str(), *status))
        .collect();
    seen.sort_by_key(|(connector, _)| *connector);
    assert_eq!(
        seen,
        [
            ("github", SyncStatus::Failed),
            ("zoom", SyncStatus::Incomplete)
        ]
    );
    truncate(&ch).await;
}

#[tokio::test]
#[ignore = "needs a live ClickHouse"]
async fn the_failed_sync_of_a_listed_instance_shows_behind_many_other_instances() {
    let Some(ch) = client_or_skip() else { return };
    let _guard = crate::test_support::SYNC_EVENTS_LOCK.lock().await;
    ch.system_query("CREATE DATABASE IF NOT EXISTS ingestion_history")
        .execute()
        .await
        .expect("create sync history database");
    apply_migration(&ch, MIGRATION).await;
    truncate(&ch).await;
    let at = ago(Utc::now(), 10);
    let others: Vec<String> = (0..600)
        .map(|index| format!("example-{index:03}"))
        .collect();
    let mut rows: Vec<Row<'_>> = others
        .iter()
        .map(|connector| sync("1", connector, "succeeded", &at))
        .collect();
    rows.push(sync("2", "zzz-example", "failed", &at));
    insert(&ch, &rows).await;

    let finished = read_finished(
        ch.scoped(&caller()).expect("scope"),
        &[("zzz-example", SOURCE)],
    )
    .await
    .expect("read finished syncs");

    let key = InstanceKey {
        connector: "zzz-example".to_owned(),
        tenant_id: TENANT.to_owned(),
        source_id: SOURCE.to_owned(),
    };
    let unlisted = InstanceKey {
        connector: "example-000".to_owned(),
        ..key.clone()
    };
    assert_eq!(finished.get(&key), Some(&SyncStatus::Failed));
    assert_eq!(finished.get(&unlisted), None);
    truncate(&ch).await;
}
