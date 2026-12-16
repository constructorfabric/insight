use insight_clickhouse::QuotaExceeded;
use toolkit_canonical_errors::{CanonicalError, resource_error};

#[resource_error("gts.cf.insight.identity_resolution.profile.v1~")]
pub struct ProfileError;

#[resource_error("gts.cf.insight.identity_resolution.persons_seed.v1~")]
pub struct PersonsSeedError;

#[resource_error("gts.cf.insight.identity_resolution.persons_sync.v1~")]
pub struct PersonsSyncError;

#[resource_error("gts.cf.insight.identity_resolution.access.v1~")]
pub struct AccessError;

#[resource_error("gts.cf.insight.identity_resolution.role.v1~")]
pub struct RoleError;

#[resource_error("gts.cf.insight.identity_resolution.person_role.v1~")]
pub struct PersonRoleError;

#[resource_error("gts.cf.insight.identity_resolution.visibility.v1~")]
pub struct VisibilityError;

#[resource_error("gts.cf.insight.identity_resolution.subchart.v1~")]
pub struct SubchartError;

#[resource_error("gts.cf.insight.identity_resolution.correction.v1~")]
pub struct CorrectionError;

#[resource_error("gts.cf.insight.identity_resolution.person_search.v1~")]
pub struct PersonSearchError;

pub(crate) fn quota_refusal(operation: &str, error: &anyhow::Error) -> Option<CanonicalError> {
    let quota = QuotaExceeded::find(error.as_ref())?;
    Some(insight_http_retry_after::quota_refusal(
        operation,
        quota.retry_after(),
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;

    use super::quota_refusal;

    const SPENT: &str = "Code: 201. DB::Exception: Quota for user `insight_identity` for 60s \
                         has been exceeded: read_rows = 101/100. (QUOTA_EXCEEDED)";

    fn read_failure(message: &str) -> anyhow::Error {
        let warehouse = insight_clickhouse::Error::from(clickhouse::error::Error::BadResponse(
            message.to_owned(),
        ));
        anyhow::Error::new(warehouse).context("evidence read")
    }

    #[tokio::test]
    async fn a_spent_tenant_quota_answers_429_with_retry_after() -> anyhow::Result<()> {
        let refusal = quota_refusal("evidence read", &read_failure(SPENT))
            .ok_or_else(|| anyhow::anyhow!("a spent quota should be refused"))?;

        let response = insight_http_retry_after::retry_after_header(refusal.into_response()).await;

        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            response.headers().get(header::RETRY_AFTER),
            Some(&header::HeaderValue::from(60_u64))
        );
        Ok(())
    }

    #[test]
    fn every_other_warehouse_failure_is_not_a_quota_refusal() {
        for message in [
            "Code: 241. Memory limit exceeded",
            "Code: 60. UNKNOWN_TABLE",
        ] {
            assert!(
                quota_refusal("evidence read", &read_failure(message)).is_none(),
                "{message}"
            );
        }
    }
}
