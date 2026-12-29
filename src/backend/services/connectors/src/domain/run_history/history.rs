use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use sea_orm::{DatabaseConnection, FromQueryResult, Value};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{StageWait, WaitKind, store::sql};
use crate::domain::connector_health::{ConnectorHealth, ConnectorHealthResponse};
use crate::domain::connector_schedules::Tenant;
use crate::domain::connector_schedules::resources::Resources;

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
#[schema(discriminator(property_name = "kind", mapping(
    ("connection" = "#/components/schemas/ConnectionWait"),
    ("lock" = "#/components/schemas/LockWait"),
    ("placement" = "#/components/schemas/PlacementWait")
)))]
pub(crate) enum RunStageWait {
    Connection(ConnectionWait),
    Lock(LockWait),
    Placement(PlacementWait),
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum LockWaitKind {
    Lock,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct LockWait {
    kind: LockWaitKind,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub holder: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum ConnectionWaitKind {
    Connection,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConnectionWait {
    kind: ConnectionWaitKind,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub holder_started_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum PlacementWaitKind {
    Placement,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlacementWait {
    kind: PlacementWaitKind,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub blocked_by_sync: bool,
    pub reason: Option<String>,
    pub withdrawn_job: Option<String>,
    pub episode_started_at: Option<DateTime<Utc>>,
}

impl RunStageWait {
    fn new(wait: StageWait, record: &Record, workflows: &HashMap<&str, &Record>) -> Self {
        match wait.kind {
            WaitKind::Connection => Self::Connection(ConnectionWait {
                kind: ConnectionWaitKind::Connection,
                started_at: wait.started_at,
                ended_at: wait.ended_at,
                holder_started_at: holder_start(&wait, record, workflows),
            }),
            WaitKind::Lock => Self::Lock(LockWait {
                kind: LockWaitKind::Lock,
                started_at: wait.started_at,
                ended_at: wait.ended_at,
                holder: wait.holder,
            }),
            WaitKind::Placement => Self::Placement(PlacementWait {
                kind: PlacementWaitKind::Placement,
                started_at: wait.started_at,
                ended_at: wait.ended_at,
                blocked_by_sync: wait.blocked_by_sync,
                reason: wait.reason,
                withdrawn_job: wait.withdrawn_job,
                episode_started_at: wait.episode_started_at,
            }),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub(crate) struct RunStage {
    pub waits: Vec<RunStageWait>,
    pub airbyte_job_id: Option<String>,
    pub stage: String,
    pub attempt: u32,
    pub status: String,
    pub queued_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>,
    pub reason: Option<String>,
    pub resources: Option<Resources>,
    pub peak_query_memory_bytes: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub(crate) struct Run {
    pub sync_id: String,
    pub execution_started_at: DateTime<Utc>,
    pub status: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>,
    pub wait_ms: Option<u64>,
    pub load_ms: Option<u64>,
    pub transform_ms: Option<u64>,
    pub records_reported: Option<u64>,
    pub stages: Vec<RunStage>,
}

#[derive(Clone, FromQueryResult)]
struct Record {
    workflow_name: String,
    waits: Option<String>,
    airbyte_job_id: Option<String>,
    sync_id: String,
    insight_tenant_id: Uuid,
    connector: String,
    source_id: String,
    run_status: Option<String>,
    run_start: DateTime<Utc>,
    execution_started_at: DateTime<Utc>,
    run_end: Option<DateTime<Utc>>,
    workflow_end: Option<DateTime<Utc>>,
    stage: String,
    attempt: u32,
    status: String,
    queued_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
    reason: Option<String>,
    records_reported: Option<u64>,
    resources: Option<String>,
    peak_query_memory_bytes: Option<u64>,
}

impl Record {
    fn unobserved_start(&self, waits: &[StageWait]) -> bool {
        self.started_at.is_none()
            && (matches!(
                self.status.as_str(),
                "succeeded" | "failed" | "loading" | "transforming"
            ) || self.status == "cancelled" && waits.is_empty())
    }
}

const RUN_COLUMNS: &str = "r.sync_id,r.workflow_name,r.insight_tenant_id,r.connector,r.source_id,IF(r.ready_at IS NOT NULL,'succeeded',r.status) AS run_status,r.started_at AS run_start,r.execution AS execution_started_at,COALESCE(r.ready_at,r.finished_at) AS run_end,r.finished_at AS workflow_end,CAST(s.waits AS CHAR) AS waits,s.airbyte_job_id,COALESCE(s.stage,'') AS stage,CAST(COALESCE(s.attempt,0) AS UNSIGNED) AS attempt,COALESCE(s.status,'') AS status,COALESCE(s.queued_at,r.started_at) AS queued_at,s.started_at,s.finished_at,s.reason,s.records_reported,CAST(s.resources AS CHAR) AS resources,s.peak_query_memory_bytes";
fn ms(from: DateTime<Utc>, to: DateTime<Utc>) -> u64 {
    u64::try_from((to - from).num_milliseconds()).unwrap_or_default()
}
fn stage_status(status: &str, waits: &[StageWait], now: DateTime<Utc>) -> String {
    let episode = waits
        .iter()
        .filter_map(|wait| wait.episode_started_at)
        .min();
    if status == "queued"
        && waits.iter().any(|wait| {
            let start = match wait.kind {
                WaitKind::Connection => return false,
                WaitKind::Lock => wait.started_at,
                WaitKind::Placement => episode.unwrap_or(wait.started_at),
            };
            wait.ended_at.is_none() && now - start > chrono::Duration::hours(3)
        })
    {
        return "wait_warning".into();
    }
    status.into()
}

fn total(intervals: &mut [(DateTime<Utc>, DateTime<Utc>)]) -> u64 {
    intervals.sort_unstable();
    let mut sum: u64 = 0;
    let mut covered = None;
    for &(from, to) in intervals.iter() {
        let start = from.max(covered.unwrap_or(from));
        sum = sum.saturating_add(ms(start, to));
        covered = Some(to.max(start));
    }
    sum
}

fn waits(r: &Record) -> Vec<StageWait> {
    r.waits
        .as_deref()
        .and_then(|json| super::stored_waits(json).ok())
        .unwrap_or_default()
}

fn run_duration(
    stages: &[RunStage],
    status: &str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    initial_waits: &mut [(DateTime<Utc>, DateTime<Utc>)],
    unobserved_bronze: bool,
) -> Option<u64> {
    if !unobserved_bronze {
        let first = stages
            .iter()
            .filter(|stage| stage.stage != "connector-checks")
            .filter_map(|stage| stage.started_at)
            .min();
        if let Some(first) = first {
            return Some(ms(first, end));
        }
        if matches!(
            status,
            "queued" | "wait_warning" | "starting" | "checking_start"
        ) {
            return None;
        }
    }

    if initial_waits.iter().any(|&(_, stop)| stop == end) {
        return None;
    }
    Some(ms(start, end).saturating_sub(total(initial_waits)))
}

fn run_status(first: &Record, stages: &[RunStage]) -> String {
    first.run_status.clone().unwrap_or_else(|| {
        if stages
            .iter()
            .any(|s| s.status == "wait_timeout" && s.finished_at.is_none())
        {
            return "wait_timeout".to_owned();
        }
        stages
            .iter()
            .rev()
            .find(|s| s.finished_at.is_none())
            .map_or("starting", |s| s.status.as_str())
            .to_owned()
    })
}

fn build(records: &[Record], now: DateTime<Utc>, workflows: &HashMap<&str, &Record>) -> Run {
    let first = &records[0];
    let end = first.run_end.unwrap_or(now);
    let mut wait_intervals = Vec::new();
    let mut initial_waits = 0;
    let mut loads = Vec::new();
    let mut transforms = Vec::new();
    let mut wait_known = true;
    let mut load_known = true;
    let mut transform_known = true;
    let mut latest_bronze = None;
    let mut stages = Vec::new();
    let mut reported = None;
    for r in records {
        if r.stage.is_empty() {
            continue;
        }
        let stage_waits = waits(r);
        let until = r.finished_at.or(r.workflow_end).unwrap_or(now);
        let unobserved_start = r.unobserved_start(&stage_waits);
        if unobserved_start && r.stage != "connector-checks" {
            wait_known = false;
        }
        if r.stage == "bronze" && latest_bronze.is_none_or(|(attempt, _)| r.attempt > attempt) {
            latest_bronze = Some((r.attempt, unobserved_start));
        }
        if r.status == "checking_start" || r.status == "unknown" || unobserved_start {
            if r.stage == "bronze" {
                load_known = false;
            } else if r.stage != "connector-checks" {
                transform_known = false;
            }
        }
        if r.stage != "connector-checks" {
            wait_intervals.extend(stage_waits.iter().filter_map(|wait| {
                let stop = wait.ended_at.unwrap_or(until).min(end);
                let start = wait.started_at.max(first.run_start);
                (start < stop).then_some((start, stop))
            }));
            if stages.is_empty() {
                initial_waits = wait_intervals.len();
            }
        }
        if let Some(start) = r.started_at {
            if r.stage == "bronze" {
                loads.push((start, until));
            } else if r.stage != "connector-checks" {
                transforms.push((start, until));
            }
        }
        if r.stage == "bronze" && r.records_reported.is_some() {
            reported = r.records_reported;
        }
        stages.push(RunStage {
            status: stage_status(&r.status, &stage_waits, now),
            waits: stage_waits
                .into_iter()
                .map(|wait| RunStageWait::new(wait, r, workflows))
                .collect(),
            airbyte_job_id: r.airbyte_job_id.clone(),
            stage: r.stage.clone(),
            attempt: r.attempt,
            queued_at: r.queued_at,
            started_at: r.started_at,
            finished_at: r.finished_at,
            duration_ms: r.started_at.map(|start| ms(start, until)),
            reason: r.reason.clone(),
            resources: r.resources.as_deref().and_then(|raw| {
                if r.stage == "bronze" {
                    serde_json::from_str(raw).ok()
                } else {
                    Resources::parse(raw).ok()
                }
            }),
            peak_query_memory_bytes: r.peak_query_memory_bytes,
        });
    }
    let status = run_status(first, &stages);
    Run {
        sync_id: first.sync_id.clone(),
        execution_started_at: first.execution_started_at,
        duration_ms: run_duration(
            &stages,
            &status,
            first.run_start,
            end,
            &mut wait_intervals[..initial_waits],
            latest_bronze.is_some_and(|(_, unobserved)| unobserved),
        ),
        status,
        started_at: first.run_start,
        finished_at: first.run_end,
        wait_ms: wait_known.then(|| total(&mut wait_intervals)),
        load_ms: load_known.then(|| total(&mut loads)),
        transform_ms: transform_known.then(|| total(&mut transforms)),
        records_reported: reported,
        stages,
    }
}

type Instance = (Uuid, String, String);

fn holder_start(
    wait: &StageWait,
    record: &Record,
    workflows: &HashMap<&str, &Record>,
) -> Option<DateTime<Utc>> {
    workflows
        .get(wait.holder.as_deref()?)
        .filter(|holder| {
            holder.insight_tenant_id == record.insight_tenant_id
                && holder.connector == record.connector
                && holder.source_id == record.source_id
                && holder.sync_id != record.sync_id
                && holder.run_start <= wait.started_at
                && holder.workflow_end.is_none_or(|end| end >= wait.started_at)
        })
        .map(|holder| holder.run_start)
}

fn grouped(rows: Vec<Record>, now: DateTime<Utc>) -> BTreeMap<Instance, Vec<Run>> {
    let mut jobs: HashMap<String, Vec<Record>> = HashMap::new();
    for row in rows {
        jobs.entry(row.sync_id.clone()).or_default().push(row);
    }
    let mut instances: BTreeMap<Instance, Vec<Run>> = BTreeMap::new();
    let workflows = jobs
        .values()
        .map(|records| (records[0].workflow_name.as_str(), &records[0]))
        .collect();
    for rs in jobs.values() {
        let r = &rs[0];
        let run = build(rs, now, &workflows);
        instances
            .entry((
                r.insight_tenant_id,
                r.connector.clone(),
                r.source_id.clone(),
            ))
            .or_default()
            .push(run);
    }
    for runs in instances.values_mut() {
        runs.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| b.sync_id.cmp(&a.sync_id))
        });
    }
    instances
}

pub(crate) async fn enrich(
    db: &DatabaseConnection,
    stand: &str,
    tenant: Tenant,
    output: &mut ConnectorHealthResponse,
) -> Result<(), sea_orm::DbErr> {
    let query = format!(
        "WITH instances AS (
            SELECT DISTINCT stand,insight_tenant_id,connector,source_id
            FROM ingestion_runs FORCE INDEX (instance_runs) WHERE stand=? AND insight_tenant_id=?
         ), selected AS (
            SELECT (SELECT sync_id FROM ingestion_runs FORCE INDEX (instance_runs)
                    WHERE stand=i.stand AND insight_tenant_id=i.insight_tenant_id AND connector=i.connector AND source_id=i.source_id
                    ORDER BY started_at DESC,sync_id DESC LIMIT 1) AS sync_id FROM instances i
            UNION
            SELECT (SELECT sync_id FROM ingestion_runs FORCE INDEX (instance_runs)
                    WHERE stand=i.stand AND insight_tenant_id=i.insight_tenant_id AND connector=i.connector AND source_id=i.source_id
                    AND finished_at IS NULL AND ready_at IS NULL
                    ORDER BY started_at ASC,sync_id ASC LIMIT 1) FROM instances i
            UNION
            SELECT (SELECT sync_id FROM ingestion_runs FORCE INDEX (instance_runs)
                    WHERE stand=i.stand AND insight_tenant_id=i.insight_tenant_id AND connector=i.connector AND source_id=i.source_id
                    AND (ready_at IS NOT NULL OR status='succeeded')
                    ORDER BY started_at DESC,sync_id DESC LIMIT 1) FROM instances i
         ) SELECT {RUN_COLUMNS} FROM selected k
           JOIN ingestion_runs r ON r.sync_id=k.sync_id
           LEFT JOIN ingestion_stage_attempts s ON s.sync_id=r.sync_id
           ORDER BY s.queued_at,s.id"
    );
    let records = Record::find_by_statement(sql(query, vec![stand.into(), tenant.id().into()]))
        .all(db)
        .await?;
    for ((tenant, name, source), mut runs) in grouped(records, Utc::now()) {
        let tenant = tenant.to_string();
        let idx = output.connectors.iter().position(|r| {
            r.connector == name && r.tenant_id == tenant && r.source_id.as_deref() == Some(&source)
        });
        let idx = idx.unwrap_or_else(|| {
            output.connectors.push(ConnectorHealth {
                connector: name,
                tenant_id: tenant,
                source_id: Some(source),
                configured: false,
                schedule: None,
                schedule_request: None,
                last_sync: None,
                latest_run: None,
                last_successful_run: None,
                condition: None,
                status: None,
                actions: None,
            });
            output.connectors.len() - 1
        });
        let row = &mut output.connectors[idx];
        row.last_successful_run = runs.iter().find(|r| r.status == "succeeded").cloned();
        row.latest_run = runs
            .iter()
            .rev()
            .find(|run| run.finished_at.is_none())
            .cloned()
            .or_else(|| runs.drain(..).next());
        output.history_available = true;
    }
    Ok(())
}
pub(crate) async fn runs(
    db: &DatabaseConnection,
    stand: &str,
    connector: &str,
    tenant: Tenant,
    source: Option<&str>,
) -> Result<Vec<Run>, sea_orm::DbErr> {
    let Some(source) = source else {
        return Ok(Vec::new());
    };
    let params: Vec<Value> = vec![
        stand.into(),
        connector.into(),
        tenant.id().into(),
        source.into(),
    ];
    let query = format!(
        "SELECT {RUN_COLUMNS}
              FROM (SELECT sync_id
              FROM ingestion_runs FORCE INDEX (instance_runs)
              WHERE stand=?
              AND connector=?
              AND insight_tenant_id=?
              AND source_id=?
              ORDER BY started_at DESC,sync_id DESC
              LIMIT 50) recent
              JOIN ingestion_runs r ON r.sync_id=recent.sync_id
              LEFT JOIN ingestion_stage_attempts s ON s.sync_id=recent.sync_id
              ORDER BY s.queued_at,s.id"
    );
    let rs = Record::find_by_statement(sql(query, params))
        .all(db)
        .await?;
    let mut results: Vec<_> = grouped(rs, Utc::now()).into_values().flatten().collect();
    results.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| b.sync_id.cmp(&a.sync_id))
    });
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(records: &[Record], now: DateTime<Utc>) -> Run {
        super::build(records, now, &HashMap::new())
    }

    fn queued_record(start: DateTime<Utc>) -> Record {
        Record {
            workflow_name: "example-sync".into(),
            waits: Some(
                serde_json::json!([{"kind": "connection", "started_at": start}]).to_string(),
            ),
            airbyte_job_id: None,
            sync_id: "example".into(),
            insight_tenant_id: super::super::TEST_TENANT.id(),
            connector: "example-connector".into(),
            source_id: "main".into(),
            run_status: None,
            run_start: start,
            execution_started_at: start,
            run_end: None,
            workflow_end: None,
            stage: "bronze".into(),
            attempt: 1,
            status: "queued".into(),
            queued_at: start,
            started_at: None,
            finished_at: None,
            reason: None,
            records_reported: None,
            resources: None,
            peak_query_memory_bytes: None,
        }
    }

    #[test]
    fn connection_wait_names_only_a_matching_holder_and_excludes_the_queue_from_duration()
    -> anyhow::Result<()> {
        let at = |minute| DateTime::UNIX_EPOCH + chrono::Duration::minutes(minute);
        let holder = Record {
            sync_id: "active".into(),
            workflow_name: "earlier".into(),
            status: "loading".into(),
            started_at: Some(at(2)),
            waits: None,
            ..queued_record(at(1))
        };
        let waiting = Record {
            waits: Some(
                serde_json::json!([{
                    "kind": "connection", "started_at": at(3), "holder": "earlier"
                }])
                .to_string(),
            ),
            ..queued_record(at(3))
        };
        let key = (
            waiting.insight_tenant_id,
            waiting.connector.clone(),
            waiting.source_id.clone(),
        );
        let runs = grouped(vec![holder.clone(), waiting.clone()], at(4));
        let runs = &runs[&key];
        let lock = |run: &Run| serde_json::json!(&run.stages[0].waits[0]);
        assert_eq!(
            lock(&runs[0])["holder_started_at"],
            serde_json::json!(at(1))
        );
        assert_eq!(lock(&runs[0])["kind"], "connection");
        assert!(lock(&runs[0]).get("holder").is_none());
        assert_eq!(runs[0].duration_ms, None);
        assert_eq!(runs[0].wait_ms, Some(60_000));
        assert_eq!(runs[1].duration_ms, Some(120_000));

        for other in [
            Record {
                source_id: "other".into(),
                ..holder.clone()
            },
            Record {
                workflow_end: Some(at(2)),
                ..holder.clone()
            },
            Record {
                run_start: at(4),
                ..holder
            },
        ] {
            let runs = grouped(vec![other, waiting.clone()], at(5));
            let waiter = runs[&key]
                .iter()
                .find(|r| r.sync_id == waiting.sync_id)
                .ok_or_else(|| anyhow::anyhow!("missing queued run"))?;
            assert!(lock(waiter)["holder_started_at"].is_null());
            assert!(lock(waiter).get("holder").is_none());
        }

        let own = Record {
            workflow_name: "earlier".into(),
            ..waiting
        };
        let runs = grouped(vec![own], at(5));
        assert!(lock(&runs[&key][0])["holder_started_at"].is_null());
        Ok(())
    }

    #[test]
    fn cancellation_during_the_initial_wait_has_no_run_duration() {
        let start = DateTime::UNIX_EPOCH;
        let queued = start + chrono::Duration::seconds(2);
        let end = start + chrono::Duration::minutes(3);
        let record = Record {
            run_start: start,
            run_status: Some("cancelled".into()),
            run_end: Some(end),
            status: "cancelled".into(),
            finished_at: Some(end),
            waits: Some(
                serde_json::json!([{
                    "kind": "connection", "started_at": queued, "ended_at": end
                }])
                .to_string(),
            ),
            ..queued_record(queued)
        };
        let run = build(&[record], end);
        assert_eq!(run.duration_ms, None);
        assert_eq!(run.wait_ms, Some(178_000));
    }

    #[test]
    fn a_superseded_bronze_attempt_does_not_extend_an_observed_retry() {
        let at = |minute| DateTime::UNIX_EPOCH + chrono::Duration::minutes(minute);
        let cancelled = Record {
            run_status: Some("succeeded".into()),
            execution_started_at: at(100),
            run_end: Some(at(165)),
            status: "cancelled".into(),
            finished_at: Some(at(100)),
            waits: None,
            ..queued_record(at(0))
        };
        let retry = Record {
            attempt: 2,
            status: "succeeded".into(),
            queued_at: at(100),
            started_at: Some(at(100)),
            finished_at: Some(at(165)),
            ..cancelled.clone()
        };
        let mut records = [cancelled, retry];
        for _ in 0..2 {
            let run = build(&records, at(180));
            assert_eq!(
                run.duration_ms,
                Some(3_900_000),
                "first attempt {}",
                records[0].attempt
            );
            records.reverse();
        }
    }

    #[test]
    fn an_unobserved_bronze_start_keeps_the_load_in_run_duration() {
        let at = |minute| DateTime::UNIX_EPOCH + chrono::Duration::minutes(minute);
        for (minutes, expected) in [(0, 3_900_000), (10, 3_300_000)] {
            let bronze = Record {
                status: "succeeded".into(),
                run_status: Some("succeeded".into()),
                run_end: Some(at(65)),
                finished_at: Some(at(60)),
                waits: (minutes > 0).then(|| {
                    serde_json::json!([{
                        "kind": "connection", "started_at": at(0), "ended_at": at(minutes)
                    }])
                    .to_string()
                }),
                ..queued_record(at(0))
            };
            let transform = Record {
                stage: "transform-staging".into(),
                queued_at: at(60),
                started_at: Some(at(60)),
                finished_at: Some(at(65)),
                waits: None,
                ..bronze.clone()
            };
            let run = build(&[bronze, transform], at(90));
            assert_eq!(run.duration_ms, Some(expected), "waited {minutes} minutes");
            assert_eq!(run.load_ms, None);
            assert_eq!(run.transform_ms, Some(300_000));
        }
    }

    #[test]
    fn unobserved_stage_starts_keep_elapsed_time_except_initial_waits() {
        let at = |minute| DateTime::UNIX_EPOCH + chrono::Duration::minutes(minute);
        for (minutes, expected) in [(0, 3_600_000), (10, 3_000_000)] {
            let record = Record {
                status: "succeeded".into(),
                run_status: Some("succeeded".into()),
                run_end: Some(at(60)),
                finished_at: Some(at(60)),
                waits: Some(
                    serde_json::json!([{
                        "kind": "connection", "started_at": at(0), "ended_at": at(minutes)
                    }])
                    .to_string(),
                ),
                ..queued_record(at(0))
            };
            let run = build(&[record], at(90));
            assert_eq!(run.duration_ms, Some(expected), "waited {minutes} minutes");
        }
    }

    #[test]
    fn seven_hours_on_the_connection_lock_never_warn() {
        let start = DateTime::UNIX_EPOCH;
        let run = build(&[queued_record(start)], start + chrono::Duration::hours(7));
        assert_eq!(run.stages[0].status, "queued");
        assert_eq!(run.status, "queued");
    }

    #[test]
    fn queue_warning_starts_after_three_hours() {
        let start = DateTime::UNIX_EPOCH;
        let record = Record {
            stage: "transform-staging".into(),
            waits: Some(serde_json::json!([{"kind":"lock","started_at":start}]).to_string()),
            ..queued_record(start)
        };
        for (minutes, expected) in [(179, "queued"), (180, "queued"), (181, "wait_warning")] {
            let now = start + chrono::Duration::minutes(minutes);
            assert_eq!(
                stage_status(&record.status, &waits(&record), now),
                expected,
                "waited {minutes} minutes"
            );
        }
    }

    #[test]
    fn capacity_warning_uses_the_episode_across_withdrawals_and_unplaced_resends()
    -> anyhow::Result<()> {
        let at = |minutes| DateTime::<Utc>::UNIX_EPOCH + chrono::Duration::minutes(minutes);
        let mut waits = super::super::stored_waits(
            &serde_json::json!([
                {"kind": "placement", "started_at": at(1), "ended_at": at(20),
                 "episode_started_at": at(1), "withdrawn_job": "19"},
                {"kind": "placement", "started_at": at(161),
                 "episode_started_at": at(2), "withdrawn_job": "20"}
            ])
            .to_string(),
        )?;
        for resent in [false, true] {
            if resent {
                waits[1].ended_at = Some(at(170));
                waits.extend(super::super::stored_waits(
                    &serde_json::json!([
                        {"kind": "placement", "started_at": at(171)}
                    ])
                    .to_string(),
                )?);
            }
            assert_eq!(stage_status("queued", &waits, at(181)), "queued");
            assert_eq!(stage_status("queued", &waits, at(182)), "wait_warning");
            assert_eq!(stage_status("loading", &waits, at(182)), "loading");
        }
        waits[2].ended_at = Some(at(182));
        assert_eq!(stage_status("queued", &waits, at(183)), "queued");
        Ok(())
    }

    #[test]
    fn unobserved_worker_start_keeps_stage_and_wait_durations_unknown() {
        let now = Utc::now();
        let record = Record {
            workflow_name: "example-sync".into(),
            waits: None,
            airbyte_job_id: Some("12".into()),
            sync_id: "uid".into(),
            insight_tenant_id: super::super::TEST_TENANT.id(),
            connector: "jira".into(),
            source_id: "source".into(),
            run_status: Some("cancelled".into()),
            run_start: now - chrono::Duration::minutes(20),
            execution_started_at: now - chrono::Duration::minutes(20),
            run_end: Some(now),
            workflow_end: Some(now),
            stage: "bronze".into(),
            attempt: 1,
            status: "succeeded".into(),
            queued_at: now - chrono::Duration::minutes(18),
            started_at: None,
            finished_at: Some(now),
            reason: None,
            records_reported: Some(120),
            resources: None,
            peak_query_memory_bytes: None,
        };
        let run = build(std::slice::from_ref(&record), now);
        assert_eq!(run.records_reported, Some(120));
        assert_eq!(run.wait_ms, None);
        assert_eq!(run.load_ms, None);
        assert_eq!(run.stages[0].duration_ms, None);
        assert_eq!(run.transform_ms, Some(0));

        let mut cancelled = Record {
            stage: "transform-staging".into(),
            status: "cancelled".into(),
            ..record
        };
        let run = build(std::slice::from_ref(&cancelled), now);
        assert_eq!(run.wait_ms, None);
        assert_eq!(run.transform_ms, None);
        cancelled.waits = Some(
            serde_json::json!([{
                "kind": "lock", "started_at": cancelled.queued_at, "ended_at": now,
                "holder": "example"
            }])
            .to_string(),
        );
        let run = build(std::slice::from_ref(&cancelled), now);
        assert_eq!(run.wait_ms, Some(18 * 60 * 1000));
        assert_eq!(run.transform_ms, Some(0));
        assert_eq!(
            serde_json::json!(&run.stages[0].waits[0])["holder"],
            "example"
        );

        cancelled.waits = None;
        cancelled.started_at = Some(now);
        let run = build(std::slice::from_ref(&cancelled), now);
        assert_eq!(run.wait_ms, Some(0));
        assert!(run.stages[0].waits.is_empty());
        let from = now - chrono::Duration::seconds(20);
        let to = now - chrono::Duration::seconds(8);
        cancelled.waits = Some(
            serde_json::json!([{
                "kind": "placement", "started_at": from, "ended_at": to,
                "holder": "example-tenant-connection", "blocked_by_sync": true
            }])
            .to_string(),
        );
        let run = build(&[cancelled], now);
        assert_eq!(run.wait_ms, Some(12_000));
        let payload = serde_json::json!(&run.stages[0].waits[0]);
        assert_eq!(payload["kind"], "placement");
        assert!(payload.get("holder").is_none());
        assert_eq!(payload["blocked_by_sync"], true);
        let mut invalid = payload;
        invalid["holder"] = serde_json::json!("example-tenant-connection");
        assert!(serde_json::from_value::<RunStageWait>(invalid).is_err());
    }

    #[test]
    fn wait_time_ends_when_gold_is_ready() {
        let at = |second| DateTime::<Utc>::UNIX_EPOCH + chrono::Duration::seconds(second);
        let record = |name: &str, kind, from, until| Record {
            workflow_name: "example-sync".into(),
            waits: Some(
                serde_json::json!([{"kind": kind, "started_at": at(from), "ended_at": at(until)}])
                    .to_string(),
            ),
            airbyte_job_id: None,
            sync_id: "uid".into(),
            insight_tenant_id: super::super::TEST_TENANT.id(),
            connector: "jira".into(),
            source_id: "source".into(),
            run_status: Some("succeeded".into()),
            run_start: at(0),
            execution_started_at: at(0),
            run_end: Some(at(10)),
            workflow_end: Some(at(100)),
            stage: name.into(),
            attempt: 1,
            status: "queued".into(),
            queued_at: at(from),
            started_at: None,
            finished_at: Some(at(until)),
            reason: None,
            records_reported: None,
            resources: None,
            peak_query_memory_bytes: None,
        };
        let run = build(
            &[
                record("transform-jira-staging", "lock", 2, 4),
                record("identity-seed", "placement", 8, 12),
                record("connector-checks", "placement", 20, 50),
            ],
            at(100),
        );
        assert_eq!(run.wait_ms, Some(4000));
        assert_eq!(run.stages.len(), 3);
    }

    #[test]
    fn overlap_counts_elapsed_time_once() {
        let at = DateTime::<Utc>::UNIX_EPOCH;
        let after = |millis| at + chrono::Duration::milliseconds(millis);
        assert_eq!(
            total(&mut [
                (after(20), after(40)),
                (at, after(30)),
                (after(60), after(65))
            ]),
            45
        );
    }
}
