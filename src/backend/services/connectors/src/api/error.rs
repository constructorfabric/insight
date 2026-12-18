use insight_clickhouse::QuotaExceeded;
use toolkit_canonical_errors::{CanonicalError, resource_error};

#[resource_error("gts.cf.insight.analytics_api.connector_health.v1~")]
pub struct ConnectorHealthError;

/// Resource namespace for `/v1/ingestion*` (the admin ingestion-intensity read
/// over the bronze ops view), scoped to the caller's tenant.
#[resource_error("gts.cf.insight.analytics_api.ingestion.v1~")]
pub struct IngestionError;

pub(super) fn quota_refusal(
    operation: &str,
    error: &(dyn std::error::Error + 'static),
) -> Option<CanonicalError> {
    let quota = QuotaExceeded::find(error)?;
    Some(insight_http_retry_after::quota_refusal(
        operation,
        quota.retry_after(),
    ))
}

pub(super) fn identity_unavailable() -> CanonicalError {
    CanonicalError::internal("failed to verify caller permissions").create()
}

#[derive(Debug)]
#[toolkit_canonical_errors::resource_error("gts.cf.insight.connectors_api.schedule.v1~")]
pub(super) struct ConnectorScheduleError;

#[derive(Debug)]
#[resource_error("gts.cf.insight.connectors_api.sync.v1~")]
pub(super) struct ConnectorSyncError;

#[derive(Debug)]
#[resource_error("gts.cf.insight.connectors_api.catalog.v1~")]
pub(super) struct ConnectorCatalogError;

#[derive(Debug)]
#[resource_error("gts.cf.insight.connectors_api.instance.v1~")]
pub(super) struct ConnectorInstanceError;

#[cfg(test)]
mod tests {
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;

    use super::quota_refusal;
    use crate::domain::connector_schedules::Error as ScheduleError;
    use crate::domain::sync_actions::Error as SyncError;

    type R = Result<(), Box<dyn std::error::Error>>;

    fn warehouse(message: &str) -> insight_clickhouse::Error {
        clickhouse::error::Error::BadResponse(message.to_owned()).into()
    }

    const SPENT: &str = "Code: 201. DB::Exception: Quota for user `insight_connectors` for 3600s \
                         has been exceeded: queries = 11/10. (QUOTA_EXCEEDED)";

    #[tokio::test]
    async fn a_spent_tenant_quota_answers_429_with_retry_after() -> R {
        let refusals = [
            quota_refusal("connector schedule", &warehouse(SPENT)),
            quota_refusal(
                "connector schedule",
                &ScheduleError::SyncHistory(warehouse(SPENT)),
            ),
            quota_refusal(
                "connector schedule",
                &SyncError::Schedule(ScheduleError::SyncHistory(warehouse(SPENT))),
            ),
        ];

        for refusal in refusals {
            let refusal = refusal.ok_or("a spent quota should be refused")?;
            let response =
                insight_http_retry_after::retry_after_header(refusal.into_response()).await;
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(
                response.headers().get(header::RETRY_AFTER),
                Some(&header::HeaderValue::from(3600_u64))
            );
        }
        Ok(())
    }

    #[test]
    fn every_other_warehouse_failure_keeps_its_own_answer() {
        for message in [
            "Code: 241. DB::Exception: Memory limit exceeded. (MEMORY_LIMIT_EXCEEDED)",
            "Code: 60. DB::Exception: Table x does not exist. (UNKNOWN_TABLE)",
        ] {
            assert!(
                quota_refusal(
                    "connector schedule",
                    &ScheduleError::SyncHistory(warehouse(message))
                )
                .is_none(),
                "{message}"
            );
        }
    }
}
