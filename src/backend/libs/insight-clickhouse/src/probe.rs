//! A probe answers a background job that polls system tables across the
//! cluster. The job reads "no rows" as "nothing happened" and records that
//! for good, so a replica the probe could not reach must fail the probe, not
//! drop out of the answer. The job also gives up on a probe after a short
//! wait; the server stops the probe by then, so abandoned scans do not pile
//! up behind each poll.

use std::num::NonZeroU64;

const EXECUTION_LIMIT: &str = "max_execution_time";
const SKIP_UNAVAILABLE_REPLICAS: &str = "skip_unavailable_shards";
const NEVER: &str = "0";

pub(crate) fn settings(limit_secs: NonZeroU64) -> [(&'static str, String); 2] {
    [
        (EXECUTION_LIMIT, limit_secs.to_string()),
        (SKIP_UNAVAILABLE_REPLICAS, NEVER.to_owned()),
    ]
}
