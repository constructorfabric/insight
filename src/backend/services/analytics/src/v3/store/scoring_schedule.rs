use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bullmq::job_scheduler::RepeatOptions;
use bullmq::options::{JobOptions, RedisConnectionOptions};
use bullmq::types::{BackoffStrategy, RemoveOnFinish};
use bullmq::worker::CancellationToken as JobCancellation;
use bullmq::{Job, Queue, QueueOptions, Worker, WorkerOptions};
use serde_json::Value;

use crate::v3::domain::access::TenantId;

const QUEUE: &str = "insight-v3-scoring-nightly";
const SCHEDULER_PREFIX: &str = "nightly";
const JOB: &str = "score";
const LISTING_BOUND: isize = 10_000;
const CLOSE_TIMEOUT_MS: u64 = 10_000;
const STALLED_INTERVAL_MS: u64 = 30_000;
const FINISHED_RUNS_KEPT: usize = 30;

#[derive(Debug, thiserror::Error)]
#[error("the nightly scoring schedule did not answer: {0}")]
pub(crate) struct NightlyScheduleError(#[source] bullmq::Error);

#[async_trait]
pub(crate) trait NightlyRun: Send + Sync {
    async fn run(&self, tenant: TenantId) -> Result<Value, String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct NightlyJob {
    tenant: TenantId,
}

// INVARIANT: the bare prefix is the single scheduler of an older release;
// `ensure` removes it.
fn scheduler_id(tenant: TenantId) -> String {
    format!("{SCHEDULER_PREFIX}:{}", tenant.uuid().simple())
}

fn is_nightly(scheduler_id: &str) -> bool {
    scheduler_id == SCHEDULER_PREFIX
        || scheduler_id
            .strip_prefix(SCHEDULER_PREFIX)
            .is_some_and(|rest| rest.starts_with(':'))
}

pub(crate) struct NightlySchedule {
    queue: Queue,
}

impl NightlySchedule {
    pub(crate) async fn connect(redis_url: &str) -> Result<Self, NightlyScheduleError> {
        let queue = Queue::with_options(
            QUEUE,
            QueueOptions {
                connection: connection(redis_url),
                ..Default::default()
            },
        )
        .await
        .map_err(NightlyScheduleError)?;

        Ok(Self { queue })
    }

    pub(crate) async fn ensure(
        &self,
        tenants: &[TenantId],
        pattern: &str,
        attempts: u32,
        backoff: Duration,
    ) -> Result<(), NightlyScheduleError> {
        for tenant in tenants {
            self.upsert(*tenant, pattern, attempts, backoff).await?;
        }

        let kept: Vec<String> = tenants.iter().map(|tenant| scheduler_id(*tenant)).collect();
        self.remove_except(&kept).await
    }

    async fn upsert(
        &self,
        tenant: TenantId,
        pattern: &str,
        attempts: u32,
        backoff: Duration,
    ) -> Result<(), NightlyScheduleError> {
        let data = serde_json::to_value(NightlyJob { tenant })
            .map_err(|error| NightlyScheduleError(error.into()))?;
        self.queue
            .upsert_job_scheduler(
                &scheduler_id(tenant),
                RepeatOptions {
                    pattern: Some(pattern.to_owned()),
                    ..Default::default()
                },
                Some(JOB),
                Some(data),
                Some(JobOptions {
                    attempts: Some(attempts),
                    backoff: Some(BackoffStrategy::Fixed(millis(backoff))),
                    remove_on_complete: Some(RemoveOnFinish::Count(FINISHED_RUNS_KEPT)),
                    remove_on_fail: Some(RemoveOnFinish::Count(FINISHED_RUNS_KEPT)),
                    ..JobOptions::default()
                }),
            )
            .await
            .map_err(NightlyScheduleError)?;

        Ok(())
    }

    pub(crate) async fn remove(&self) -> Result<(), NightlyScheduleError> {
        self.remove_except(&[]).await
    }

    async fn remove_except(&self, kept: &[String]) -> Result<(), NightlyScheduleError> {
        let listed = self
            .queue
            .get_job_schedulers(0, LISTING_BOUND, true)
            .await
            .map_err(NightlyScheduleError)?;

        for scheduler in listed {
            if !is_nightly(&scheduler.key) || kept.contains(&scheduler.key) {
                continue;
            }
            self.queue
                .remove_job_scheduler(&scheduler.key)
                .await
                .map_err(NightlyScheduleError)?;
        }

        Ok(())
    }
}

impl fmt::Debug for NightlySchedule {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NightlySchedule")
            .finish_non_exhaustive()
    }
}

pub(crate) struct NightlyWorker {
    worker: Worker,
}

impl NightlyWorker {
    pub(crate) async fn start(
        redis_url: &str,
        nightly: Arc<dyn NightlyRun>,
        lock: Duration,
    ) -> Result<Self, NightlyScheduleError> {
        let options = WorkerOptions {
            connection: connection(redis_url),
            concurrency: 1,
            lock_duration: millis(lock),
            stalled_interval: STALLED_INTERVAL_MS,
            ..Default::default()
        };
        let worker = Worker::with_options(
            QUEUE,
            move |job: Job, _: JobCancellation| {
                let nightly = Arc::clone(&nightly);
                async move { score(&*nightly, &job).await }
            },
            options,
        )
        .await
        .map_err(NightlyScheduleError)?;

        Ok(Self { worker })
    }

    pub(crate) async fn stop(&self) {
        if let Err(error) = self.worker.close(CLOSE_TIMEOUT_MS).await {
            tracing::warn!(%error, "the nightly scoring worker did not close cleanly");
        }
    }
}

impl fmt::Debug for NightlyWorker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NightlyWorker")
            .field("worker", &self.worker.id())
            .finish()
    }
}

fn connection(redis_url: &str) -> RedisConnectionOptions {
    RedisConnectionOptions {
        url: redis_url.to_owned(),
        ..Default::default()
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

async fn score(nightly: &dyn NightlyRun, job: &Job) -> Result<Value, bullmq::Error> {
    let attempt = job.attempts_made().saturating_add(1);
    if job.data().get("tenant").is_none() {
        tracing::info!(
            job_id = job.id(),
            "A nightly scoring run without a tenant was skipped. Each tenant has its own nightly run."
        );
        return Ok(serde_json::json!({ "skipped": "untenanted" }));
    }
    let NightlyJob { tenant } = serde_json::from_value(job.data().clone())?;

    match nightly.run(tenant).await {
        Ok(summary) => {
            tracing::info!(
                %tenant,
                attempt,
                run_id = summary["run_id"].as_str(),
                scored = summary["scored"].as_u64(),
                "nightly scoring run stored"
            );
            Ok(summary)
        }
        Err(reason) => {
            tracing::warn!(
                %tenant,
                attempt,
                reason,
                "nightly scoring run failed; it runs again after the backoff"
            );
            Err(bullmq::Error::InvalidConfig(reason))
        }
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use bullmq::Job;
    use serde_json::{Value, json};

    use super::{NightlyRun, is_nightly, scheduler_id, score};
    use crate::v3::domain::access::TenantId;

    struct Fixed(Result<Value, String>);

    #[async_trait]
    impl NightlyRun for Fixed {
        async fn run(&self, _tenant: TenantId) -> Result<Value, String> {
            self.0.clone()
        }
    }

    struct Seen(std::sync::Mutex<Vec<TenantId>>);

    #[async_trait]
    impl NightlyRun for Seen {
        async fn run(&self, tenant: TenantId) -> Result<Value, String> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(tenant);
            Ok(json!({}))
        }
    }

    fn tenant(n: u128) -> TenantId {
        TenantId::new(uuid::Uuid::from_u128(n)).unwrap_or_else(|| panic!("not nil"))
    }

    fn job() -> Job {
        Job::new("score", json!({ "tenant": TenantId::TEST }), None)
    }

    #[tokio::test]
    async fn a_nightly_job_runs_as_the_tenant_it_names() {
        let seen = Seen(std::sync::Mutex::new(Vec::new()));
        let tenant_b = tenant(0xb);

        let done = score(
            &seen,
            &Job::new("score", json!({ "tenant": tenant_b }), None),
        )
        .await;

        assert!(done.is_ok(), "{done:?}");
        assert_eq!(
            *seen
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            [tenant_b]
        );
    }

    #[tokio::test]
    async fn a_nightly_job_without_a_tenant_runs_as_no_one() {
        let seen = Seen(std::sync::Mutex::new(Vec::new()));

        let done = score(&seen, &Job::new("score", json!({}), None)).await;

        assert!(
            done.is_ok(),
            "the old job is finished, not retried: {done:?}"
        );
        assert!(
            seen.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty()
        );
    }

    #[test]
    fn each_tenant_has_its_own_nightly_scheduler() {
        let a = scheduler_id(tenant(0xa));
        let b = scheduler_id(tenant(0xb));

        assert_ne!(a, b);
        for (key, nightly) in [
            (a.as_str(), true),
            ("nightly", true),
            ("nightlyish", false),
            ("rule:abc", false),
        ] {
            assert_eq!(is_nightly(key), nightly, "should decide: {key}");
        }
    }

    #[tokio::test]
    async fn a_stored_nightly_run_completes_the_job() {
        let done = score(&Fixed(Ok(json!({"run_id": "run-1", "scored": 6}))), &job()).await;

        let Ok(summary) = done else {
            panic!("the job should complete: {done:?}");
        };
        assert_eq!(summary["run_id"], "run-1");
    }

    #[tokio::test]
    async fn a_failed_nightly_run_fails_the_job_so_bullmq_retries_it() {
        let done = score(
            &Fixed(Err("a scoring run is in progress".to_owned())),
            &job(),
        )
        .await;

        let Err(error) = done else {
            panic!("the job should fail");
        };
        assert!(
            !matches!(error, bullmq::Error::Unrecoverable(_)),
            "a retry needs a recoverable error: {error}"
        );
    }
}
