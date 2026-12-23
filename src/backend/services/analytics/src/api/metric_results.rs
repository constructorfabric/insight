use std::collections::HashMap;
use std::sync::Arc;

use authenticator_sdk::Bearer;
use axum::Json;
use axum::extract::Extension;
use axum::http::HeaderMap;
use futures::stream::{self, StreamExt};
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;

use super::AppState;
use crate::api::error::MetricError;
use crate::config::VisibilityPolicy;
use crate::domain::metric_access::authorize_tenant_metrics;
use crate::domain::metric_definitions::MetricDefinition;
use crate::domain::metric_drilldown::load_capabilities;
use crate::domain::metric_results::{
    BatchItem, BreakdownQueryRow, CompiledQuery, HistogramQueryRow, MetricResultDto,
    MetricResultViewDto, MetricResultsRequest, MetricResultsResponse, PeerPopulation, PeerWideRow,
    PeriodWideRow, PlannedQuery, PooledHistogramQueryRow, RankingQueryRow, RankingResults,
    RollupQueryRow, SourcePresenceQueryRow, TimeseriesQueryRow, UnattributedQueryRow,
    UnbatchedView, ValidatedMetricResultsRequest, ViewAbsence, ViewFailure, build_breakdown_view,
    build_histogram_view, build_metric_result, build_peer_view, build_period_view,
    build_pooled_histogram_view, build_ranked_groups, build_rollup_view,
    build_source_presence_view, build_timeseries_view, build_unattributed_view, demux_peer_rows,
    demux_period_rows, enforce_view_row_limit, plan_queries, plan_rankings, validate_request,
};
use crate::domain::person_visibility::authorize_person_ids;
use crate::infra::metrics::QueryKind;
use crate::infra::query::{QueryFetchError, fetch_json_rows};

const QUERY_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Requester<'a> {
    Http(&'a HeaderMap),
    // SAFETY: an in-process service caller sees every person of its tenant;
    // the caller checks who may see the answer.
    Service,
}

pub async fn query_metric_results(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    Json(req): Json<MetricResultsRequest>,
) -> Result<Json<MetricResultsResponse>, CanonicalError> {
    metric_results(&state, &ctx, Requester::Http(&headers), req)
        .await
        .map(Json)
}

pub(crate) async fn metric_results(
    state: &Arc<AppState>,
    ctx: &SecurityContext,
    requester: Requester<'_>,
    req: MetricResultsRequest,
) -> Result<MetricResultsResponse, CanonicalError> {
    authorize_tenant_request(state, ctx, &req)?;
    let req = validate_request(&state.db, ctx, req).await?;
    authorize_person_request(state, ctx, requester, &req).await?;
    authorize_unattributed_request(state, requester, &req).await?;

    let (metrics, absence_context) = tokio::join!(
        compute_metrics(state, &req, requester),
        crate::domain::person_absences::load(&state.ch, &req),
    );

    Ok(MetricResultsResponse {
        metrics: metrics?,
        absence_context,
    })
}

async fn compute_metrics(
    state: &Arc<AppState>,
    req: &ValidatedMetricResultsRequest,
    requester: Requester<'_>,
) -> Result<Vec<MetricResultDto>, CanonicalError> {
    let metric_keys = req
        .metrics
        .iter()
        .map(|metric| metric.def.key().to_owned())
        .collect::<Vec<_>>();
    let capabilities = load_capabilities(&state.db, req.tenant_id(), &metric_keys);
    let (ranking_results, capabilities) = tokio::join!(collect_rankings(state, req), capabilities);
    let peer_population = peer_population(state.config.visibility_policy);
    let planned = plan_queries(req, &ranking_results, peer_population)?;

    let mut views_by_metric: Vec<Vec<Option<Result<MetricResultViewDto, ViewAbsence>>>> = req
        .metrics
        .iter()
        .map(|metric| (0..metric.views.len()).map(|_| None).collect())
        .collect();

    let mut results = stream::iter(planned)
        .map(|query| execute_planned(state, req, query))
        .buffer_unordered(QUERY_CONCURRENCY);
    while let Some(result) = results.next().await {
        for view in result {
            views_by_metric[view.metric_index][view.view_index] = Some(view.view);
        }
    }

    let failed_views = views_by_metric
        .iter()
        .flatten()
        .filter(|view| matches!(view, Some(Err(ViewAbsence::Failed(_)))))
        .count();
    let admin = failed_views > 0 && admin_for_error_detail(state, requester).await;
    if failed_views > 0 {
        tracing::warn!(
            failed_views,
            "metric-results answered with per-view failures"
        );
    }

    let capabilities = match capabilities {
        Ok(capabilities) => capabilities,
        Err(error) => {
            tracing::warn!(error = ?error, "metric drilldown capability load failed");
            HashMap::default()
        }
    };
    let mut metrics = Vec::with_capacity(req.metrics.len());
    for (idx, metric) in req.metrics.iter().enumerate() {
        let mut views = Vec::with_capacity(metric.views.len());
        for (view_index, view) in views_by_metric[idx].drain(..).enumerate() {
            let Some(view) = view else {
                return Err(CanonicalError::internal("missing metric view result").create());
            };
            let view = match view {
                Ok(view) => {
                    enforce_view_row_limit(&view, format!("metrics[{idx}].views[{view_index}]"))?;
                    view
                }
                Err(absence) => absence.into_view(admin),
            };
            views.push(view);
        }
        let selection = crate::domain::metric_results::MetricResultSelectionDto {
            metric_key: metric.def.key().to_owned(),
            entity: if req.entity.is_tenant() {
                crate::domain::metric_results::MetricResultsEntityDto::Tenant {}
            } else {
                crate::domain::metric_results::MetricResultsEntityDto::Person {
                    ids: req.entity.entity_ids(),
                }
            },
            period: crate::domain::metric_results::MetricResultsPeriodDto {
                from: req.from.to_string(),
                to: req.to.to_string(),
            },
            filters: metric
                .filters
                .iter()
                .map(
                    |filter| crate::domain::metric_results::MetricDimensionFilterDto {
                        dimension: filter.dimension.clone(),
                        values: filter.values.clone(),
                    },
                )
                .collect(),
        };

        let mut result = build_metric_result(&metric.def, views, selection);
        result.drilldown = capabilities.get(metric.def.key()).cloned();
        metrics.push(result);
    }

    Ok(metrics)
}

fn peer_population(visibility_policy: VisibilityPolicy) -> PeerPopulation {
    match visibility_policy {
        VisibilityPolicy::OrgChart => PeerPopulation::DeclaredCohort,
        VisibilityPolicy::Flat => PeerPopulation::Tenant,
    }
}

fn authorize_tenant_request(
    state: &AppState,
    ctx: &SecurityContext,
    req: &MetricResultsRequest,
) -> Result<(), CanonicalError> {
    if req.entity.is_tenant() {
        authorize_tenant_metrics(
            state
                .config
                .effective(ctx.subject_tenant_id())
                .tenant_metrics_enabled,
        )?;
    }

    Ok(())
}

async fn authorize_person_request(
    state: &AppState,
    ctx: &SecurityContext,
    requester: Requester<'_>,
    req: &ValidatedMetricResultsRequest,
) -> Result<(), CanonicalError> {
    let Some(person_ids) = req.entity.person_ids() else {
        return Ok(());
    };
    let Requester::Http(headers) = requester else {
        return Ok(());
    };

    authorize_person_ids(
        &state.identity,
        ctx,
        &Bearer::forwarded(headers)?,
        person_ids,
    )
    .await
}

async fn authorize_unattributed_request(
    state: &AppState,
    requester: Requester<'_>,
    req: &ValidatedMetricResultsRequest,
) -> Result<(), CanonicalError> {
    if !req.asks_unattributed() || !unattributed_needs_admin(state.config.visibility_policy) {
        return Ok(());
    }

    match requester {
        Requester::Http(headers) => super::require_admin(state, headers, unattributed_denied).await,
        Requester::Service => Err(unattributed_denied()),
    }
}

fn unattributed_needs_admin(visibility_policy: VisibilityPolicy) -> bool {
    match visibility_policy {
        VisibilityPolicy::Flat => false,
        VisibilityPolicy::OrgChart => true,
    }
}

fn unattributed_denied() -> CanonicalError {
    MetricError::permission_denied()
        .with_reason("unattributed_requires_admin")
        .create()
}

struct MetricViewResult {
    metric_index: usize,
    view_index: usize,
    view: Result<MetricResultViewDto, ViewAbsence>,
}

async fn collect_rankings(
    state: &Arc<AppState>,
    req: &ValidatedMetricResultsRequest,
) -> RankingResults {
    let mut ranking_results = RankingResults::default();
    let mut rankings = stream::iter(plan_rankings(req))
        .map(|ranking| {
            let state = Arc::clone(state);
            async move {
                let comment = format!("metric-results:ranking:{}", ranking.key.rank_metric_key);
                let outcome = match fetch_rows::<RankingQueryRow>(
                    &state,
                    &req.ctx,
                    ranking.query,
                    QueryKind::Ranking,
                    &comment,
                )
                .await
                {
                    Ok(rows) => build_ranked_groups(&ranking.dimensions, rows)
                        .map_err(|e| assembly_failure(&e, &comment)),
                    Err(absence) => Err(absence),
                };
                (ranking.key, outcome)
            }
        })
        .buffer_unordered(QUERY_CONCURRENCY);

    while let Some((key, outcome)) = rankings.next().await {
        match outcome {
            Ok(groups) => {
                ranking_results.groups.insert(key, groups);
            }
            Err(absence) => {
                ranking_results.absences.insert(key, absence);
            }
        }
    }
    ranking_results
}

async fn execute_planned(
    state: &Arc<AppState>,
    req: &ValidatedMetricResultsRequest,
    planned: PlannedQuery,
) -> Vec<MetricViewResult> {
    match planned {
        PlannedQuery::PeriodBatch { items, query } => {
            let comment = batch_log_comment("period", &items);
            let outcome = match fetch_rows::<PeriodWideRow>(
                state,
                &req.ctx,
                query,
                QueryKind::PeriodBatch,
                &comment,
            )
            .await
            {
                Ok(rows) => demux_period_rows(&items, rows, req.compare_to.is_some())
                    .map_err(|e| assembly_failure(&e, &comment)),
                Err(absence) => Err(absence),
            };
            match outcome {
                Ok(rows_by_item) => items
                    .iter()
                    .zip(rows_by_item)
                    .map(|(item, rows)| {
                        view_result(item, Ok(build_period_view(&item.def, req, rows)))
                    })
                    .collect(),
                Err(absence) => settle_batch(&items, &absence),
            }
        }
        PlannedQuery::PeerBatch { items, query } => {
            let comment = batch_log_comment("peer", &items);
            let outcome = match fetch_rows::<PeerWideRow>(
                state,
                &req.ctx,
                query,
                QueryKind::PeerBatch,
                &comment,
            )
            .await
            {
                Ok(rows) => {
                    demux_peer_rows(&items, rows).map_err(|e| assembly_failure(&e, &comment))
                }
                Err(absence) => Err(absence),
            };
            match outcome {
                Ok(rows_by_item) => items
                    .iter()
                    .zip(rows_by_item)
                    .map(|(item, rows)| view_result(item, Ok(build_peer_view(rows))))
                    .collect(),
                Err(absence) => settle_batch(&items, &absence),
            }
        }
        PlannedQuery::SourcePresenceBatch { items, query } => {
            let comment = batch_log_comment("source-presence", &items);
            match fetch_rows::<SourcePresenceQueryRow>(
                state,
                &req.ctx,
                query,
                QueryKind::SourcePresence,
                &comment,
            )
            .await
            {
                Ok(rows) => items
                    .iter()
                    .map(|item| view_result(item, Ok(build_source_presence_view(req, &rows))))
                    .collect(),
                Err(absence) => settle_batch(&items, &absence),
            }
        }
        PlannedQuery::Single {
            metric_index,
            view_index,
            def,
            view,
            query,
        } => {
            let view = build_single_view(state, req, &def, view, query).await;
            vec![MetricViewResult {
                metric_index,
                view_index,
                view,
            }]
        }
        PlannedQuery::Unanswered {
            metric_index,
            view_index,
            absence,
        } => vec![MetricViewResult {
            metric_index,
            view_index,
            view: Err(absence),
        }],
    }
}

async fn build_single_view(
    state: &Arc<AppState>,
    req: &ValidatedMetricResultsRequest,
    def: &MetricDefinition,
    view: UnbatchedView,
    query: CompiledQuery,
) -> Result<MetricResultViewDto, ViewAbsence> {
    match view {
        UnbatchedView::Timeseries {
            bucket, dimensions, ..
        } => {
            let comment = format!("metric-results:timeseries:{}", def.key());
            let rows = fetch_rows::<TimeseriesQueryRow>(
                state,
                &req.ctx,
                query,
                QueryKind::Timeseries,
                &comment,
            )
            .await?;
            build_timeseries_view(def, req, bucket, &dimensions, rows)
                .map_err(|e| assembly_failure(&e, &comment))
        }
        UnbatchedView::Breakdown { dimensions } => {
            let comment = format!("metric-results:breakdown:{}", def.key());
            let rows = fetch_rows::<BreakdownQueryRow>(
                state,
                &req.ctx,
                query,
                QueryKind::Breakdown,
                &comment,
            )
            .await?;
            build_breakdown_view(req, &dimensions, rows, &state.external_links)
                .map_err(|e| assembly_failure(&e, &comment))
        }
        UnbatchedView::Rollup { dimensions } => {
            let comment = format!("metric-results:rollup:{}", def.key());
            let rows =
                fetch_rows::<RollupQueryRow>(state, &req.ctx, query, QueryKind::Rollup, &comment)
                    .await?;
            build_rollup_view(&dimensions, rows).map_err(|e| assembly_failure(&e, &comment))
        }
        UnbatchedView::Histogram => {
            let comment = format!("metric-results:histogram:{}", def.key());
            let rows = fetch_rows::<HistogramQueryRow>(
                state,
                &req.ctx,
                query,
                QueryKind::Histogram,
                &comment,
            )
            .await?;
            Ok(build_histogram_view(req, rows))
        }
        UnbatchedView::PooledHistogram { dimensions } => {
            let comment = format!("metric-results:pooled-histogram:{}", def.key());
            let rows = fetch_rows::<PooledHistogramQueryRow>(
                state,
                &req.ctx,
                query,
                QueryKind::PooledHistogram,
                &comment,
            )
            .await?;
            build_pooled_histogram_view(rows, &dimensions)
                .map_err(|e| assembly_failure(&e, &comment))
        }
        UnbatchedView::Unattributed => {
            let comment = format!("metric-results:unattributed:{}", def.key());
            let rows = fetch_rows::<UnattributedQueryRow>(
                state,
                &req.ctx,
                query,
                QueryKind::Unattributed,
                &comment,
            )
            .await?;
            build_unattributed_view(rows).map_err(|e| assembly_failure(&e, &comment))
        }
    }
}

fn settle_batch(items: &[BatchItem], absence: &ViewAbsence) -> Vec<MetricViewResult> {
    items
        .iter()
        .map(|item| view_result(item, Err(absence.clone())))
        .collect()
}

fn assembly_failure(error: &CanonicalError, comment: &str) -> ViewAbsence {
    tracing::error!(error = ?error, comment, "metric view assembly failed");
    ViewFailure::from_assembly_error(comment).into()
}

async fn admin_for_error_detail(state: &AppState, requester: Requester<'_>) -> bool {
    let Requester::Http(headers) = requester else {
        return false;
    };
    match super::is_admin_caller(state, headers).await {
        Ok(admin) => admin,
        Err(error) => {
            tracing::warn!(error = ?error, "admin check for error detail failed; using generic messages");
            false
        }
    }
}

fn batch_log_comment(kind: &str, items: &[BatchItem]) -> String {
    let keys = items
        .iter()
        .map(|item| item.def.key())
        .collect::<Vec<_>>()
        .join(",");
    format!("metric-results:{kind}-batch:{keys}")
}

fn view_result(
    item: &BatchItem,
    view: Result<MetricResultViewDto, ViewAbsence>,
) -> MetricViewResult {
    MetricViewResult {
        metric_index: item.metric_index,
        view_index: item.view_index,
        view,
    }
}

async fn fetch_rows<T>(
    state: &Arc<AppState>,
    ctx: &SecurityContext,
    query: CompiledQuery,
    kind: QueryKind,
    log_comment: &str,
) -> Result<Vec<T>, ViewAbsence>
where
    T: serde::de::DeserializeOwned,
{
    fetch_json_rows(&state.ch, ctx, &query.sql, &query.params, kind, log_comment)
        .await
        .map_err(|error| match error {
            QueryFetchError::Submit(message) | QueryFetchError::Fetch(message) => {
                ViewAbsence::from_query_error(&message)
            }
            QueryFetchError::Timeout => ViewFailure::timeout().into(),
            QueryFetchError::Parse(message) => ViewFailure::from_parse_error(&message).into(),
        })
}

#[cfg(test)]
mod tests {
    use crate::config::VisibilityPolicy;
    use crate::domain::metric_results::PeerPopulation;

    use super::{peer_population, unattributed_denied, unattributed_needs_admin};

    #[test]
    fn the_unattributed_share_needs_an_admin_only_under_an_org_chart() {
        assert!(unattributed_needs_admin(VisibilityPolicy::OrgChart));
        assert!(!unattributed_needs_admin(VisibilityPolicy::Flat));
    }

    #[test]
    fn a_refused_unattributed_read_is_forbidden() {
        use axum::response::IntoResponse;

        let status = unattributed_denied().into_response().status();

        assert_eq!(status, axum::http::StatusCode::FORBIDDEN);
    }

    #[test]
    fn visibility_policy_selects_peer_population() {
        assert_eq!(
            peer_population(VisibilityPolicy::OrgChart),
            PeerPopulation::DeclaredCohort
        );
        assert_eq!(
            peer_population(VisibilityPolicy::Flat),
            PeerPopulation::Tenant
        );
    }
}
