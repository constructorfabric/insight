use std::time::Duration;

use crate::missing_relation::reported_code;

/// A read the warehouse refused because the caller's quota bucket is spent
/// (`QUOTA_EXCEEDED`, 201). A tenant-bound read keys the bucket by tenant, so
/// one tenant's refusal leaves the others' reads running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the warehouse quota is spent; retry in {}s", .retry_after.as_secs())]
pub struct QuotaExceeded {
    retry_after: Duration,
}

const QUOTA_EXCEEDED: u32 = 201;
/// The longest a bucket can stay spent when the message names no interval:
/// the interval the chart provisions by default.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(60);
const INTERVAL_MARKER: &str = " for ";
const INTERVAL_END: &str = "s has been exceeded";

impl QuotaExceeded {
    #[must_use]
    pub fn from_error(error: &clickhouse::error::Error) -> Option<Self> {
        Self::from_message(&error.to_string())
    }

    #[must_use]
    pub fn from_message(message: &str) -> Option<Self> {
        (reported_code(message)? == QUOTA_EXCEEDED).then(|| Self {
            retry_after: interval(message).unwrap_or(DEFAULT_RETRY_AFTER),
        })
    }

    /// The spent quota that `error` or one of its sources reports.
    #[must_use]
    pub fn find(error: &(dyn std::error::Error + 'static)) -> Option<Self> {
        std::iter::successors(Some(error), |cause| cause.source())
            .filter_map(|cause| cause.downcast_ref::<clickhouse::error::Error>())
            .find_map(Self::from_error)
    }

    /// The quota interval: the bucket refills at the latest when it ends.
    #[must_use]
    pub fn retry_after(self) -> Duration {
        self.retry_after
    }
}

/// `Quota for user `u` for 3600s has been exceeded: ...` names the interval.
/// The end time beside it is in the server's time zone, so it is not used.
fn interval(message: &str) -> Option<Duration> {
    let before_end = &message[..message.find(INTERVAL_END)?];
    let digits = &before_end[before_end.rfind(INTERVAL_MARKER)? + INTERVAL_MARKER.len()..];
    digits
        .parse::<u64>()
        .ok()
        .filter(|secs| *secs > 0)
        .map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spent_bucket_reads_as_quota_exceeded_with_its_interval() {
        let cases = [
            (
                "bad response: Code: 201. DB::Exception: Quota for user `presentation` for 3600s \
                 has been exceeded: query_selects = 2/1. Interval will end at 2026-12-15 \
                 13:00:00. Name of quota template: `insight_tenant`. (QUOTA_EXCEEDED)",
                3600,
            ),
            (
                "Code: 201. DB::Exception: Quota for user `insight_identity` for 60s has been \
                 exceeded: read_rows = 101/100. (QUOTA_EXCEEDED)",
                60,
            ),
            ("Code: 201", DEFAULT_RETRY_AFTER.as_secs()),
            (
                "Code: 201. Quota for user `u` for 0s has been exceeded",
                DEFAULT_RETRY_AFTER.as_secs(),
            ),
        ];
        for (message, secs) in cases {
            assert_eq!(
                QuotaExceeded::from_message(message).map(|q| q.retry_after().as_secs()),
                Some(secs),
                "{message}"
            );
        }
    }

    #[derive(Debug, thiserror::Error)]
    #[error("domain read failed")]
    struct Wrapping(#[source] crate::Error);

    #[test]
    fn a_spent_quota_is_found_under_the_errors_that_wrap_it() {
        let spent = || {
            clickhouse::error::Error::BadResponse(
                "Code: 201. Quota for user `u` for 60s has been exceeded".to_owned(),
            )
        };
        let other = || clickhouse::error::Error::BadResponse("Code: 241. Memory".to_owned());

        let wrapped = Wrapping(crate::Error::Clickhouse(spent()));
        let not_spent = Wrapping(crate::Error::Clickhouse(other()));

        assert_eq!(
            QuotaExceeded::find(&wrapped).map(QuotaExceeded::retry_after),
            Some(Duration::from_secs(60))
        );
        assert!(QuotaExceeded::find(&spent()).is_some());
        assert_eq!(QuotaExceeded::find(&not_spent), None);
        assert_eq!(QuotaExceeded::find(&crate::Error::Timeout), None);
    }

    #[test]
    fn every_other_failure_is_not_a_quota() {
        for message in [
            "Code: 241. DB::Exception: Memory limit exceeded. (MEMORY_LIMIT_EXCEEDED)",
            "Code: 159. Timeout exceeded. (TIMEOUT_EXCEEDED)",
            "Code: 2010. novel",
            "Quota for user `u` for 60s has been exceeded",
            "Code: 60. DB::Exception: Table x does not exist. (UNKNOWN_TABLE)",
        ] {
            assert_eq!(QuotaExceeded::from_message(message), None, "{message}");
        }
    }
}
