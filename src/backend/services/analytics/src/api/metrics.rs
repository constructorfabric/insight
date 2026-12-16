use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Extension, Path};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use insight_audit::{Action, Target};
use insight_clickhouse::QuotaExceeded;
use insight_log_context::correlation_id;
use sea_orm::DbErr;
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;

use super::error::CustomMetricError;
use super::{ADMIN_ONLY, AppState, require_admin};
use crate::domain::metric_crud::{
    CustomMetric, CustomMetricListResponse, ExportCustomMetricsResponse, GraphViolation,
    ImportCustomMetricsRequest, ImportCustomMetricsResponse, MAX_IMPORT_METRICS, ReplaceOutcome,
    WriteOutcome, create_custom_metric, delete_custom_metric, export_custom_metrics,
    fetch_custom_metric, import_custom_metrics, list_custom_metrics as list_custom_metrics_repo,
    replace_custom_metric, strip_statement_terminators, validate_graph,
};
use crate::domain::metric_definitions::definition::CustomObservationSql;

const OBSERVATION_CONTRACT_COLUMNS: &str = "insight_tenant_id, source_key, entity_type, entity_id, \
    metric_date, measure_key, observed_at, value, subject_key, dimensions";

const AUDIT_TARGET: &str = "metric";
const MAX_AUDITED_IMPORT_KEYS: usize = 50;

const PROBE_MAX_EXECUTION_SECS: u32 = 5;
const PROBE_DEADLINE: Duration = Duration::from_secs(10);

pub async fn list_custom_metrics(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
) -> Result<impl IntoResponse, CanonicalError> {
    let items = list_custom_metrics_repo(&state.db, ctx.subject_tenant_id())
        .await
        .map_err(db_error)?;
    Ok(Json(CustomMetricListResponse { items }))
}

pub async fn get_custom_metric(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Path(metric_key): Path<String>,
) -> Result<impl IntoResponse, CanonicalError> {
    let metric = fetch_custom_metric(&state.db, ctx.subject_tenant_id(), &metric_key)
        .await
        .map_err(db_error)?
        .ok_or_else(|| not_found(&metric_key))?;
    Ok(Json(metric))
}

pub async fn create_custom_metric_handler(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    Json(mut graph): Json<CustomMetric>,
) -> Result<impl IntoResponse, CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    let tenant_id = ctx.subject_tenant_id();
    graph.origin = None;
    graph.observation_sql = strip_statement_terminators(&graph.observation_sql);
    validate_graph(&graph).map_err(invalid_graph)?;
    probe_observation_sql(&state.ch, &ctx, &graph.observation_sql).await?;

    match create_custom_metric(&state.db, tenant_id, &graph)
        .await
        .map_err(db_error)?
    {
        WriteOutcome::Created => {
            let created = reload(&state, tenant_id, &graph.metric_key).await?;
            state.audit.emit_request(
                &ctx,
                correlation_id(&headers),
                Action::MetricCreated,
                Target::new(AUDIT_TARGET, graph.metric_key.clone()),
                serde_json::json!({ "source_key": graph.source_key }),
            );
            Ok((StatusCode::CREATED, Json(created)))
        }
        WriteOutcome::AlreadyExists => Err(conflict(&graph.metric_key)),
    }
}

pub async fn update_custom_metric_handler(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Path(metric_key): Path<String>,
    headers: HeaderMap,
    Json(mut graph): Json<CustomMetric>,
) -> Result<impl IntoResponse, CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    let tenant_id = ctx.subject_tenant_id();
    graph.metric_key = metric_key.clone();
    graph.origin = None;
    graph.observation_sql = strip_statement_terminators(&graph.observation_sql);
    validate_graph(&graph).map_err(invalid_graph)?;
    probe_observation_sql(&state.ch, &ctx, &graph.observation_sql).await?;

    match replace_custom_metric(&state.db, tenant_id, &metric_key, &graph)
        .await
        .map_err(db_error)?
    {
        ReplaceOutcome::Replaced => {
            let updated = reload(&state, tenant_id, &metric_key).await?;
            state.audit.emit_request(
                &ctx,
                correlation_id(&headers),
                Action::MetricReplaced,
                Target::new(AUDIT_TARGET, metric_key),
                serde_json::json!({ "source_key": graph.source_key }),
            );
            Ok(Json(updated))
        }
        ReplaceOutcome::NotFound => Err(not_found(&metric_key)),
        ReplaceOutcome::SourceConflict => Err(source_conflict(&graph.source_key)),
    }
}

pub async fn delete_custom_metric_handler(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Path(metric_key): Path<String>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    let deleted = delete_custom_metric(&state.db, ctx.subject_tenant_id(), &metric_key)
        .await
        .map_err(db_error)?;
    if !deleted {
        return Err(not_found(&metric_key));
    }
    state.audit.emit_request(
        &ctx,
        correlation_id(&headers),
        Action::MetricDeleted,
        Target::new(AUDIT_TARGET, metric_key),
        serde_json::json!({}),
    );
    Ok(StatusCode::NO_CONTENT)
}

pub async fn export_custom_metrics_handler(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
) -> Result<impl IntoResponse, CanonicalError> {
    let metrics = export_custom_metrics(&state.db, ctx.subject_tenant_id())
        .await
        .map_err(db_error)?;
    Ok(Json(ExportCustomMetricsResponse { metrics }))
}

pub async fn import_custom_metrics_handler(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    Json(req): Json<ImportCustomMetricsRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    if req.metrics.len() > MAX_IMPORT_METRICS {
        return Err(invalid_graph(GraphViolation {
            field: "metrics",
            reason: format!("at most {MAX_IMPORT_METRICS} metrics per import"),
        }));
    }

    let tenant_id = ctx.subject_tenant_id();
    let mut graphs = req.metrics;
    for graph in &mut graphs {
        graph.origin = None;
        graph.observation_sql = strip_statement_terminators(&graph.observation_sql);
        validate_graph(graph).map_err(invalid_graph)?;
        probe_observation_sql(&state.ch, &ctx, &graph.observation_sql).await?;
    }

    let skipped = import_custom_metrics(&state.db, tenant_id, &graphs)
        .await
        .map_err(db_error)?;
    let imported = graphs.len() - skipped.len();
    state.audit.emit_request(
        &ctx,
        correlation_id(&headers),
        Action::MetricsImported,
        Target::new(AUDIT_TARGET, ""),
        import_details(&graphs, &skipped),
    );

    Ok(Json(ImportCustomMetricsResponse { imported, skipped }))
}

fn import_details(graphs: &[CustomMetric], skipped: &[String]) -> serde_json::Value {
    let mut not_imported = skipped.iter().peekable();
    let imported: Vec<&str> = graphs
        .iter()
        .map(|graph| graph.metric_key.as_str())
        .filter(|key| not_imported.next_if(|skipped| skipped == key).is_none())
        .collect();
    serde_json::json!({
        "imported": imported.len(),
        "skipped": skipped.len(),
        "metric_keys": imported.iter().take(MAX_AUDITED_IMPORT_KEYS).collect::<Vec<_>>(),
        "metric_keys_truncated": imported.len() > MAX_AUDITED_IMPORT_KEYS,
    })
}

async fn probe_observation_sql(
    ch: &insight_clickhouse::Client,
    ctx: &SecurityContext,
    sql: &str,
) -> Result<(), CanonicalError> {
    let source = CustomObservationSql::new(sql.to_owned()).map_err(|reason| {
        invalid_graph(GraphViolation {
            field: "observation_sql",
            reason,
        })
    })?;
    // INVARIANT: no `max_rows_to_read` here — ClickHouse enforces it against
    // the planner's storage-scan estimate before `LIMIT 0` applies, so any cap
    // rejects every real (multi-row) source while `LIMIT 0` already keeps the
    // read at zero rows.
    let from = source.render();
    let probe = format!("SELECT {OBSERVATION_CONTRACT_COLUMNS} FROM {from} LIMIT 0");

    let run = async {
        let mut cursor = ch
            .scoped(ctx)?
            .query(&probe)?
            .with_setting("max_execution_time", PROBE_MAX_EXECUTION_SECS.to_string())?
            .with_setting("max_result_rows", "0")?
            .with_setting("timeout_overflow_mode", "throw")?
            .fetch_bytes("JSONEachRow")?;
        cursor
            .collect()
            .await
            .map(|_| ())
            .map_err(insight_clickhouse::Error::from)
    };

    let outcome = match tokio::time::timeout(PROBE_DEADLINE, run).await {
        Ok(Err(error)) if let Some(quota) = QuotaExceeded::find(&error) => {
            return Err(insight_http_retry_after::quota_refusal(
                "custom metric probe",
                quota.retry_after(),
            ));
        }
        Ok(result) => result.map_err(|error| error.to_string()),
        Err(_elapsed) => Err(format!("probe exceeded {PROBE_DEADLINE:?}")),
    };

    outcome.map_err(|error| {
        tracing::warn!(error = %error, "custom observation SQL failed the column probe");
        invalid_observation()
    })
}

async fn reload(
    state: &AppState,
    tenant_id: uuid::Uuid,
    metric_key: &str,
) -> Result<CustomMetric, CanonicalError> {
    fetch_custom_metric(&state.db, tenant_id, metric_key)
        .await
        .map_err(db_error)?
        .ok_or_else(|| {
            tracing::error!(%metric_key, "custom metric vanished immediately after write");
            CanonicalError::internal("custom metric operation failed").create()
        })
}

fn invalid_graph(violation: GraphViolation) -> CanonicalError {
    CustomMetricError::invalid_argument()
        .with_field_violation(violation.field, violation.reason, "INVALID")
        .create()
}

fn invalid_observation() -> CanonicalError {
    CustomMetricError::invalid_argument()
        .with_field_violation(
            "observation_sql",
            "must emit the observation contract columns as a single read",
            "INVALID",
        )
        .create()
}

fn admin_only() -> CanonicalError {
    CustomMetricError::permission_denied()
        .with_reason(ADMIN_ONLY)
        .create()
}

fn not_found(metric_key: &str) -> CanonicalError {
    CustomMetricError::not_found("custom metric not found")
        .with_resource(metric_key.to_owned())
        .create()
}

fn conflict(metric_key: &str) -> CanonicalError {
    CustomMetricError::already_exists("custom metric already exists")
        .with_resource(metric_key.to_owned())
        .create()
}

fn source_conflict(source_key: &str) -> CanonicalError {
    CustomMetricError::already_exists("source_key already belongs to another custom metric")
        .with_resource(source_key.to_owned())
        .create()
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "used as `.map_err(db_error)`, which hands over an owned DbErr"
)]
fn db_error(error: DbErr) -> CanonicalError {
    tracing::error!(error = %error, "custom metric database operation failed");
    CanonicalError::internal("custom metric operation failed").create()
}

#[cfg(test)]
mod probe_quota_tests {
    use axum::http::StatusCode;
    use insight_clickhouse::test_support::Capture;

    use super::probe_observation_sql;

    #[tokio::test]
    async fn a_probe_the_tenant_quota_refused_answers_429_not_a_bad_source() -> anyhow::Result<()> {
        let capture = Capture::refusing(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Code: 201. DB::Exception: Quota for user `presentation` for 60s has been exceeded",
        )
        .await?;
        let ch = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            capture.url(),
            "default",
        ));

        let refused = probe_observation_sql(
            &ch,
            &crate::domain::metric_results::test_ctx(uuid::Uuid::from_u128(0x0004_391a)),
            "SELECT * FROM gold.example_observations",
        )
        .await;

        let status = refused.err().map(|error| error.status_code());
        anyhow::ensure!(status == Some(429), "got {status:?}");
        Ok(())
    }
}

#[cfg(test)]
mod probe_live_tests {
    use uuid::Uuid;

    use super::probe_observation_sql;

    const URL_VAR: &str = "INTEGRATION_TESTS_CLICKHOUSE_URL";

    fn client_or_skip() -> Option<insight_clickhouse::Client> {
        let url = std::env::var(URL_VAR).unwrap_or_default();
        if url.is_empty() {
            eprintln!("skipping: {URL_VAR} not set");
            return None;
        }
        let mut config = insight_clickhouse::Config::new(url, "default");
        if let (Ok(user), Ok(password)) = (
            std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER"),
            std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD"),
        ) && !user.is_empty()
        {
            config = config.with_auth(user, password);
        }
        Some(insight_clickhouse::Client::new(config))
    }

    const PROBE_TENANT: Uuid = Uuid::from_u128(0x2337);

    async fn create_contract_table(
        ch: &insight_clickhouse::Client,
        rows: u32,
    ) -> Result<String, insight_clickhouse::Error> {
        let table = format!("probe_live_{}", Uuid::now_v7().simple());
        ch.system_query(&format!(
            "CREATE TABLE {table} (insight_tenant_id UUID, source_key String, entity_type String, \
             entity_id UUID, metric_date Date, measure_key String, observed_at DateTime64(3), \
             value Float64, subject_key Nullable(String), \
             dimensions Array(Tuple(key String, value String, label Nullable(String)))) \
             ENGINE = MergeTree ORDER BY (insight_tenant_id, metric_date)"
        ))
        .execute()
        .await?;
        ch.system_query(&format!(
            "INSERT INTO {table} SELECT generateUUIDv4(), 'probe', 'person', generateUUIDv4(), \
             toDate('2026-01-01') + number, 'measure', now64(3), number, NULL, [] \
             FROM numbers({rows})"
        ))
        .execute()
        .await?;
        Ok(table)
    }

    async fn drop_table(ch: &insight_clickhouse::Client, table: &str) {
        let _ = ch
            .system_query(&format!("DROP TABLE IF EXISTS {table}"))
            .execute()
            .await;
    }

    #[tokio::test]
    #[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
    async fn probe_accepts_a_source_larger_than_one_row() -> anyhow::Result<()> {
        let Some(ch) = client_or_skip() else {
            return Ok(());
        };
        let table = create_contract_table(&ch, 1000).await?;

        let result = probe_observation_sql(
            &ch,
            &crate::domain::metric_results::test_ctx(PROBE_TENANT),
            &format!("SELECT * FROM {table}"),
        )
        .await;

        drop_table(&ch, &table).await;
        anyhow::ensure!(
            result.is_ok(),
            "the probe must validate columns, not source size (cf/insight#2337)"
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
    async fn probe_rejects_a_source_over_a_table_without_a_tenant() -> anyhow::Result<()> {
        let Some(ch) = client_or_skip() else {
            return Ok(());
        };
        let table = format!("probe_live_{}", Uuid::now_v7().simple());
        ch.system_query(&format!(
            "CREATE TABLE {table} (value Float64) ENGINE = MergeTree ORDER BY tuple()"
        ))
        .execute()
        .await?;

        let result = probe_observation_sql(
            &ch,
            &crate::domain::metric_results::test_ctx(PROBE_TENANT),
            &format!(
                "SELECT toUUID('{}') AS insight_tenant_id, * FROM {table}",
                Uuid::nil()
            ),
        )
        .await;

        drop_table(&ch, &table).await;
        anyhow::ensure!(
            result.is_err(),
            "a table without insight_tenant_id cannot be bound to the tenant"
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
    async fn probe_rejects_a_source_missing_contract_columns() -> anyhow::Result<()> {
        let Some(ch) = client_or_skip() else {
            return Ok(());
        };

        let result = probe_observation_sql(
            &ch,
            &crate::domain::metric_results::test_ctx(PROBE_TENANT),
            "SELECT 1 AS insight_tenant_id",
        )
        .await;

        anyhow::ensure!(
            result.is_err(),
            "a source without the contract columns must fail the probe"
        );
        Ok(())
    }
}
