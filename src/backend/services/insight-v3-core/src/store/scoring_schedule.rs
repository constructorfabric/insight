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

const QUEUE: &str = "insight-v3-scoring-nightly";
const SCHEDULER: &str = "nightly";
const JOB: &str = "score";
const CLOSE_TIMEOUT_MS: u64 = 10_000;
const STALLED_INTERVAL_MS: u64 = 30_000;
const FINISHED_RUNS_KEPT: usize = 30;

#[derive(Debug, thiserror::Error)]
#[error("the nightly scoring schedule did not answer: {0}")]
pub(crate) struct NightlyScheduleError(#[source] bullmq::Error);

#[async_trait]
pub(crate) trait NightlyRun: Send + Sync {
    async fn run(&self) -> Result<Value, String>;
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
        pattern: &str,
        attempts: u32,
        backoff: Duration,
    ) -> Result<(), NightlyScheduleError> {
        self.queue
            .upsert_job_scheduler(
                SCHEDULER,
                RepeatOptions {
                    pattern: Some(pattern.to_owned()),
                    ..Default::default()
                },
                Some(JOB),
                Some(Value::Object(serde_json::Map::new())),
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
        self.queue
            .remove_job_scheduler(SCHEDULER)
            .await
            .map_err(NightlyScheduleError)?;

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

    match nightly.run().await {
        Ok(summary) => {
            tracing::info!(
                attempt,
                run_id = summary["run_id"].as_str(),
                scored = summary["scored"].as_u64(),
                "nightly scoring run stored"
            );
            Ok(summary)
        }
        Err(reason) => {
            tracing::warn!(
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

    use super::{NightlyRun, score};

    struct Fixed(Result<Value, String>);

    #[async_trait]
    impl NightlyRun for Fixed {
        async fn run(&self) -> Result<Value, String> {
            self.0.clone()
        }
    }

    fn job() -> Job {
        Job::new("score", json!({}), None)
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
