use std::time::{Duration, Instant};

use insight_clickhouse::QuotaExceeded;
use serde::de::DeserializeOwned;
use toolkit_security::SecurityContext;
use toolkit_security::crypto::hash::Sha256;

use super::metrics::{self, ErrorClass, QueryKind, QueryOutcome};
use super::not_ready;

const QUERY_FETCH_TIMEOUT: Duration = Duration::from_mins(1);

#[derive(Debug, thiserror::Error)]
pub(crate) enum QueryFetchError {
    #[error("query submission failed: {0}")]
    Submit(String),
    #[error("query fetch timed out")]
    Timeout,
    #[error("query fetch failed: {0}")]
    Fetch(String),
    #[error("query result parsing failed: {0}")]
    Parse(String),
}

impl QueryFetchError {
    pub(crate) fn class(&self) -> ErrorClass {
        match self {
            Self::Submit(message) | Self::Fetch(message) => ErrorClass::classify(message),
            Self::Timeout => ErrorClass::Timeout,
            Self::Parse(_) => ErrorClass::ParseFailed,
        }
    }

    pub(crate) fn quota_exceeded(&self) -> Option<QuotaExceeded> {
        match self {
            Self::Submit(message) | Self::Fetch(message) => QuotaExceeded::from_message(message),
            Self::Timeout | Self::Parse(_) => None,
        }
    }
}

pub(crate) async fn fetch_json_rows<T>(
    client: &insight_clickhouse::Client,
    ctx: &SecurityContext,
    sql: &str,
    params: &[String],
    kind: QueryKind,
    log_comment: &str,
) -> Result<Vec<T>, QueryFetchError>
where
    T: DeserializeOwned,
{
    let started = Instant::now();
    let result = fetch_json_rows_inner(client, ctx, sql, params, log_comment).await;

    match &result {
        Ok(_) => metrics::record_query(kind, QueryOutcome::Success, started.elapsed()),
        Err(error) => {
            metrics::record_query(kind, QueryOutcome::Error, started.elapsed());
            metrics::record_clickhouse_error(kind, error.class());
        }
    }
    result
}

async fn fetch_json_rows_inner<T>(
    client: &insight_clickhouse::Client,
    ctx: &SecurityContext,
    sql: &str,
    params: &[String],
    log_comment: &str,
) -> Result<Vec<T>, QueryFetchError>
where
    T: DeserializeOwned,
{
    let mut query = client
        .scoped(ctx)
        .and_then(|scoped| scoped.query(sql))
        .and_then(|query| query.with_setting("log_comment", log_comment))
        .map_err(|error| {
            log_query_failure(
                &error.to_string(),
                log_comment,
                sql,
                "Tenant scope refused the ClickHouse query",
            );
            QueryFetchError::Submit(error.to_string())
        })?;
    for param in params {
        query = query.bind(param.as_str());
    }

    let mut cursor = query.fetch_bytes("JSONEachRow").map_err(|error| {
        log_query_failure(
            &error.to_string(),
            log_comment,
            sql,
            "ClickHouse query failed",
        );
        QueryFetchError::Submit(error.to_string())
    })?;
    let raw_bytes = tokio::time::timeout(QUERY_FETCH_TIMEOUT, cursor.collect())
        .await
        .map_err(|_| {
            log_query_failure(
                "timeout",
                log_comment,
                sql,
                "ClickHouse query fetch timed out",
            );
            QueryFetchError::Timeout
        })?
        .map_err(|error| {
            log_query_failure(
                &error.to_string(),
                log_comment,
                sql,
                "ClickHouse query fetch failed",
            );
            QueryFetchError::Fetch(error.to_string())
        })?;
    if raw_bytes.is_empty() {
        return Ok(Vec::new());
    }

    raw_bytes
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(serde_json::from_slice)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            log_query_failure(
                &error.to_string(),
                log_comment,
                sql,
                "failed to parse ClickHouse query rows",
            );
            QueryFetchError::Parse(error.to_string())
        })
}

pub(crate) fn log_query_failure(error: &str, log_comment: &str, sql: &str, message: &str) {
    if matches!(ErrorClass::classify(error), ErrorClass::RelationMissing) {
        not_ready::warn_throttled(error, log_comment);
        return;
    }

    let sql_hash = hex::encode(Sha256::digest(sql.as_bytes()));
    let error = scrub_query_echo(error, sql);
    tracing::error!(error = %error, comment = log_comment, sql_hash, "{message}");
}

/// Cut an error message before any point where the server starts quoting the
/// query: a literal echo of the SQL, or the ClickHouse exception phrases that
/// precede one (`failed at position …`, `… while processing query: …`,
/// `In query: …`). Everything before the earliest marker is diagnosis
/// (exception code and kind) and stays.
fn scrub_query_echo<'a>(error: &'a str, sql: &str) -> std::borrow::Cow<'a, str> {
    const ECHO_MARKERS: [&str; 3] = ["failed at position", "while processing query", "in query:"];

    let find_ascii_ci = |haystack: &str, needle: &str| {
        haystack
            .as_bytes()
            .windows(needle.len())
            .position(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
    };

    let mut cut = error.len();
    for marker in ECHO_MARKERS {
        if let Some(index) = find_ascii_ci(error, marker) {
            cut = cut.min(index);
        }
    }
    if !sql.is_empty()
        && let Some(index) = error.find(sql)
    {
        cut = cut.min(index);
    }

    if cut == error.len() {
        return std::borrow::Cow::Borrowed(error);
    }
    let kept = error.get(..cut).unwrap_or_default().trim_end();
    std::borrow::Cow::Owned(format!("{kept} <query echo scrubbed>"))
}
