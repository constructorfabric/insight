use toolkit_canonical_errors::resource_error;

#[resource_error("gts.cf.insight.analytics_api.metric.v1~")]
pub struct MetricError;

#[resource_error("gts.cf.insight.analytics_api.report.v1~")]
pub struct ReportError;

#[resource_error("gts.cf.insight.analytics_api.usage.v1~")]
pub struct UsageError;

#[resource_error("gts.cf.insight.analytics_api.feedback.v1~")]
pub struct FeedbackError;

#[resource_error("gts.cf.insight.analytics_api.ai_assist.v1~")]
pub struct AiError;

#[resource_error("gts.cf.insight.analytics_api.custom_metric.v1~")]
pub struct CustomMetricError;

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use axum::http::header::CONTENT_TYPE;
    use axum::response::IntoResponse;
    use toolkit_canonical_errors::{CanonicalError, Problem};

    use super::*;

    fn problem(err: CanonicalError) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::to_value(Problem::from(err))
    }

    const SPENT: &str = "Code: 201. DB::Exception: Quota for user `presentation` for 3600s has \
                         been exceeded: queries = 11/10. (QUOTA_EXCEEDED)";

    async fn retry_after(refusal: CanonicalError) -> Option<axum::http::HeaderValue> {
        let response = insight_http_retry_after::retry_after_header(refusal.into_response()).await;
        assert_eq!(response.status(), axum::http::StatusCode::TOO_MANY_REQUESTS);
        response
            .headers()
            .get(axum::http::header::RETRY_AFTER)
            .cloned()
    }

    #[tokio::test]
    async fn a_spent_tenant_quota_answers_429_with_retry_after()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::domain::reports::executor::ReportExecutionError;
        use crate::domain::reports::query::ReportQueryError;
        use crate::infra::query::QueryFetchError;

        let quota =
            insight_clickhouse::QuotaExceeded::from_message(SPENT).ok_or("a spent quota")?;
        let report = super::super::reports::report_failure(ReportExecutionError::Query(
            ReportQueryError::Fetch(QueryFetchError::Fetch(SPENT.to_owned())),
        ));

        let shared =
            insight_http_retry_after::quota_refusal("metric drilldown", quota.retry_after());

        for refusal in [shared, report] {
            assert_eq!(retry_after(refusal).await, Some(3600_u64.into()));
        }
        Ok(())
    }

    #[test]
    fn a_report_that_failed_for_another_reason_stays_internal() {
        use crate::domain::reports::executor::ReportExecutionError;
        use crate::domain::reports::query::ReportQueryError;
        use crate::infra::query::QueryFetchError;

        let failed = super::super::reports::report_failure(ReportExecutionError::Query(
            ReportQueryError::Fetch(QueryFetchError::Fetch("Code: 241. Memory".to_owned())),
        ));

        assert_eq!(failed.status_code(), 500);
    }

    #[test]
    fn metric_not_found_envelope() -> Result<(), Box<dyn std::error::Error>> {
        let err = MetricError::not_found("metric not found or disabled")
            .with_resource("abc-123")
            .create();
        let p = problem(err)?;
        assert_eq!(p["status"], 404);
        assert_eq!(p["title"], "Not Found");
        assert_eq!(p["detail"], "metric not found or disabled");
        assert_eq!(
            p["type"],
            "gts://gts.cf.core.errors.err.v1~cf.core.err.not_found.v1~"
        );
        assert_eq!(
            p["context"]["resource_type"],
            "gts.cf.insight.analytics_api.metric.v1~"
        );
        assert_eq!(p["context"]["resource_name"], "abc-123");
        Ok(())
    }

    #[test]
    fn metric_invalid_argument_envelope() -> Result<(), Box<dyn std::error::Error>> {
        let err = MetricError::invalid_argument()
            .with_field_violation("query_ref", "query_ref must contain SELECT", "INVALID")
            .create();
        let p = problem(err)?;
        assert_eq!(p["status"], 400);
        assert_eq!(
            p["type"],
            "gts://gts.cf.core.errors.err.v1~cf.core.err.invalid_argument.v1~"
        );
        assert_eq!(
            p["context"]["resource_type"],
            "gts.cf.insight.analytics_api.metric.v1~"
        );
        let violations = p["context"]["field_violations"]
            .as_array()
            .ok_or("field_violations must be an array")?;
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0]["field"], "query_ref");
        assert_eq!(violations[0]["reason"], "INVALID");
        Ok(())
    }

    #[test]
    fn internal_envelope_carries_no_diagnostic() -> Result<(), Box<dyn std::error::Error>> {
        let err = CanonicalError::internal("DB connection refused: 127.0.0.1:5432").create();
        let p = problem(err)?;
        assert_eq!(p["status"], 500);
        assert_eq!(
            p["type"],
            "gts://gts.cf.core.errors.err.v1~cf.core.err.internal.v1~"
        );
        assert_eq!(
            p["detail"],
            "An internal error occurred. Please retry later."
        );
        assert_eq!(p["context"], serde_json::json!({}));
        let body = serde_json::to_string(&p)?;
        assert!(
            !body.contains("DB connection refused"),
            "raw diagnostic leaked to wire: {body}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn into_response_sets_problem_json_content_type() -> Result<(), Box<dyn std::error::Error>>
    {
        let err = MetricError::not_found("metric not found or disabled")
            .with_resource("abc-123")
            .create();
        let resp = err.into_response();
        assert_eq!(resp.status(), 404);
        assert_eq!(
            resp.headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/problem+json"),
        );
        let body_bytes = to_bytes(resp.into_body(), 16 * 1024).await?;
        let body: serde_json::Value = serde_json::from_slice(&body_bytes)?;
        assert_eq!(
            body["type"],
            "gts://gts.cf.core.errors.err.v1~cf.core.err.not_found.v1~"
        );
        assert_eq!(
            body["context"]["resource_type"],
            "gts.cf.insight.analytics_api.metric.v1~"
        );
        Ok(())
    }
}
