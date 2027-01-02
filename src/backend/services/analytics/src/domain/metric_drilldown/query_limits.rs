use clickhouse::query::Query;

use insight_clickhouse::{Error, ScopedQuery};

use super::dto::{
    EVIDENCE_QUERY_MEMORY_BYTES, EVIDENCE_QUERY_READ_BYTES, EVIDENCE_QUERY_RESULT_BYTES,
    EVIDENCE_QUERY_TIMEOUT_SECS,
};

fn evidence_query_limits() -> [(&'static str, String); 4] {
    [
        (
            "max_execution_time",
            EVIDENCE_QUERY_TIMEOUT_SECS.to_string(),
        ),
        ("max_memory_usage", EVIDENCE_QUERY_MEMORY_BYTES.to_string()),
        ("max_bytes_to_read", EVIDENCE_QUERY_READ_BYTES.to_string()),
        ("max_result_bytes", EVIDENCE_QUERY_RESULT_BYTES.to_string()),
    ]
}

pub(crate) fn with_evidence_query_limits(query: ScopedQuery) -> Result<ScopedQuery, Error> {
    evidence_query_limits()
        .into_iter()
        .try_fold(query, |query, (name, value)| {
            query.with_setting(name, value)
        })
}

pub(crate) fn with_system_evidence_query_limits(query: Query) -> Query {
    evidence_query_limits()
        .into_iter()
        .fold(query, |query, (name, value)| {
            query.with_setting(name, value)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_apply_to_a_connection_free_query() -> Result<(), Error> {
        let client = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            "http://localhost:8123",
            "insight",
        ));
        let ctx = crate::domain::metric_results::test_ctx(uuid::Uuid::from_u128(1));
        let _query = with_evidence_query_limits(client.scoped(&ctx)?.query("SELECT 1")?)?;
        Ok(())
    }
}
