use std::future::Future;
use std::time::Duration;

use sea_orm::DbErr;

#[derive(Debug)]
pub(super) struct RetryPolicy {
    pub(super) attempts: u32,
    pub(super) backoff: Duration,
}

pub(super) async fn retry_on_lock_conflict<T, F, Fut>(
    operation: &'static str,
    policy: &RetryPolicy,
    is_lock_conflict: impl Fn(&DbErr) -> bool,
    mut run: F,
) -> anyhow::Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = anyhow::Result<T>>,
{
    let mut attempt = 1;
    loop {
        let result = run().await;
        let Err(error) = &result else {
            return result;
        };
        if attempt >= policy.attempts || !caused_by(error, &is_lock_conflict) {
            return result;
        }

        tracing::warn!(
            operation,
            attempt,
            max_attempts = policy.attempts,
            error = %format!("{error:#}"),
            "Transaction hit a lock conflict and rolled back. The transaction runs again."
        );
        tokio::time::sleep(policy.backoff * attempt).await;
        attempt += 1;
    }
}

fn caused_by(error: &anyhow::Error, matches: impl Fn(&DbErr) -> bool) -> bool {
    error
        .chain()
        .any(|cause| cause.downcast_ref::<DbErr>().is_some_and(&matches))
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    use super::*;
    use crate::infra::db::people_repo::PeopleRepoError;

    const POLICY: RetryPolicy = RetryPolicy {
        attempts: 3,
        backoff: Duration::ZERO,
    };

    #[derive(Debug, Clone, Copy)]
    enum Outcome {
        Success,
        Lock,
        LockInsidePeopleRepo,
        Other,
    }

    fn lock() -> DbErr {
        DbErr::Custom("lock".to_owned())
    }

    fn is_fake_lock(error: &DbErr) -> bool {
        matches!(error, DbErr::Custom(message) if message == "lock")
    }

    fn to_result(outcome: Outcome) -> anyhow::Result<()> {
        match outcome {
            Outcome::Success => Ok(()),
            Outcome::Lock => Err(lock().into()),
            Outcome::LockInsidePeopleRepo => Err(PeopleRepoError::Database(lock()).into()),
            Outcome::Other => Err(DbErr::Custom("other".to_owned()).into()),
        }
    }

    #[tokio::test]
    async fn only_a_lock_conflict_runs_the_transaction_again_and_within_the_attempt_limit() {
        use Outcome::{Lock, LockInsidePeopleRepo, Other, Success};
        for (case, outcomes, expected_runs, expected_ok) in [
            ("success on the first run", vec![Success], 1, true),
            (
                "a lock conflict, then success",
                vec![Lock, Success],
                2,
                true,
            ),
            (
                "a wrapped lock conflict, then success",
                vec![LockInsidePeopleRepo, Success],
                2,
                true,
            ),
            (
                "lock conflicts on every run",
                vec![Lock, Lock, Lock, Success],
                3,
                false,
            ),
            (
                "an error that is not a lock conflict",
                vec![Other, Success],
                1,
                false,
            ),
        ] {
            let queue = RefCell::new(VecDeque::from(outcomes));
            let runs = Cell::new(0);

            let result = retry_on_lock_conflict("test", &POLICY, is_fake_lock, || {
                runs.set(runs.get() + 1);
                let outcome = queue.borrow_mut().pop_front().unwrap_or(Success);
                std::future::ready(to_result(outcome))
            })
            .await;

            assert_eq!(runs.get(), expected_runs, "runs for: {case}");
            assert_eq!(result.is_ok(), expected_ok, "result for: {case}");
        }
    }
}
