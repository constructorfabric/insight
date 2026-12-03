use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{Extension, Query};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{Value, json};
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::{CanonicalError, Http, resource_error};
use uuid::Uuid;

use super::AppState;
use super::errors::ApiErrors;
use crate::domain::access::{Caller, PersonId};
use crate::domain::definition::DefinitionId;
use crate::domain::personal::values::ShareError;
use crate::domain::personal::values::{Asked, Team};
use crate::domain::query::time_window::{Window, WindowRequest, canonical_date};
use crate::domain::scoring::assemble::{RawValue, RosterPerson, assemble};
use crate::domain::scoring::calculate::{
    Ahead, PersonReport, Report, empty_reason, fill_sources, score, view_for,
};
use crate::domain::scoring::{
    ConfigError, DEFAULT_SCORING_VERSION, FactorSource, PresetReadings, ScoringConfig,
    UNLABELLED_SCORING_VERSION, default_config, referenced_metrics,
};
use crate::domain::surfaces::CustomError;
use crate::store::identity::IdentityError;
use crate::store::scoring::StoreError;

const MAX_WINDOW_DAYS: i64 = 400;
const ANALYTICS_TIMEOUT: Duration = Duration::from_secs(30);
const PEOPLE_BATCH: usize = 1000;
const METRICS_BATCH: usize = 50;
pub(crate) const MAX_CONCURRENT_RUNS: usize = 1;

pub(crate) struct ScoringService {
    client: authenticator_sdk::ServiceTokenClient,
    context: toolkit_security::SecurityContext,
}

impl std::fmt::Debug for ScoringService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScoringService")
            .field("tenant_id", &self.context.subject_tenant_id())
            .finish_non_exhaustive()
    }
}

impl ScoringService {
    pub(crate) fn open(
        name: &str,
        key_path: &std::path::Path,
        endpoint: &str,
        tenant_id: &str,
    ) -> Result<Self, CanonicalError> {
        let client =
            authenticator_sdk::ServiceTokenClient::from_key_file(name, key_path, endpoint)?;
        let tenant = Uuid::parse_str(tenant_id).map_err(|error| {
            CanonicalError::internal(format!("the scoring tenant is not a UUID: {error}")).create()
        })?;
        let context = toolkit_security::SecurityContext::builder()
            .subject_id(Uuid::now_v7())
            .subject_tenant_id(tenant)
            .build()
            .map_err(|error| CanonicalError::internal(error.to_string()).create())?;

        Ok(Self { client, context })
    }

    async fn bearer(&self) -> Result<String, CanonicalError> {
        self.client.bearer(&self.context).await
    }
}

#[resource_error("gts.cf.insight.insight_v3_core.scoring.v1~")]
struct ScoringApiError;

impl ApiErrors for ScoringApiError {
    fn invalid_field(field: &str, detail: String) -> CanonicalError {
        Self::invalid_argument()
            .with_field_violation(field, detail, "INVALID")
            .create()
    }

    fn timed_out(detail: &str) -> CanonicalError {
        Self::deadline_exceeded(detail).create()
    }

    fn name_taken(name: &str) -> CanonicalError {
        Self::already_exists(format!("`{name}` is already taken"))
            .with_resource(name)
            .create()
    }

    fn missing(resource: &str, detail: String) -> CanonicalError {
        Self::not_found(detail).with_resource(resource).create()
    }

    fn oversized(field: &str, detail: &str) -> CanonicalError {
        Self::invalid_argument()
            .with_field_violation(field, detail, "TOO_LARGE")
            .create()
    }
}

impl toolkit::api::api_dto::RequestApiDto for ScoringConfig {}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecalculateRequest {
    pub(crate) from: String,
    pub(crate) to: String,
    #[serde(default)]
    pub(crate) compare_from: Option<String>,
    #[serde(default)]
    pub(crate) compare_to: Option<String>,
    #[serde(default)]
    pub(crate) config_version: Option<u64>,
    /// A new scoring version for this run. A value that differs from the config's saves a copy of the config with it.
    #[serde(default)]
    pub(crate) scoring_version: Option<String>,
    /// Calculate and return a summary. Do not store a run.
    #[serde(default)]
    pub(crate) dry_run: bool,
}

#[derive(Debug, Deserialize)]
struct SaveQuery {
    #[serde(default)]
    expected_version: Option<u64>,
}

impl toolkit::api::api_dto::RequestApiDto for RecalculateRequest {}

#[derive(Debug, Deserialize)]
struct PersonQuery {
    person: Option<String>,
}

pub(crate) fn register_routes(
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: &Arc<AppState>,
) -> Router {
    let read = OperationBuilder::get("/v1/scoring")
        .operation_id("insight_v3_core.scoring.read")
        .summary("Read the latest scoring run for the people the caller can see")
        .anonymous()
        .exposed()
        .param(
            ParamSpec::query("person")
                .description("One person id. Omit it for the list of everyone the caller can see."),
        )
        .json_response(
            StatusCode::OK,
            "The latest run: a list, or one person's score when `person` is set",
        )
        .error_403(openapi)
        .error_404(openapi)
        .error_500(openapi)
        .handler(read_scores)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let config = OperationBuilder::get("/v1/scoring/config")
        .operation_id("insight_v3_core.scoring.config")
        .summary("Read the latest scoring config, or the built-in default when none is saved")
        .anonymous()
        .exposed()
        .json_response(StatusCode::OK, "The config and its version")
        .error_403(openapi)
        .error_500(openapi)
        .handler(read_config)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let save = OperationBuilder::put("/v1/scoring/config")
        .operation_id("insight_v3_core.scoring.config.put")
        .summary("Save a new scoring config version. Older versions stay as they were")
        .anonymous()
        .exposed()
        .json_request::<ScoringConfig>(openapi, "The scoring config")
        .json_response(StatusCode::OK, "The new version number")
        .error_400(openapi)
        .error_403(openapi)
        .error_500(openapi)
        .handler(save_config)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let run = OperationBuilder::post("/v1/scoring/runs")
        .operation_id("insight_v3_core.scoring.runs")
        .summary("Calculate a new scoring run for a window. Earlier runs stay as they were")
        .anonymous()
        .exposed()
        .json_request::<RecalculateRequest>(openapi, "The window and an optional config version")
        .json_response(
            StatusCode::OK,
            "The new run id and how many people were scored",
        )
        .error_400(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_429(openapi)
        .error_500(openapi)
        .handler(recalculate)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    router.merge(read).merge(config).merge(save).merge(run)
}

async fn read_config(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, CanonicalError> {
    let _caller = caller(&state, &headers).await?;
    let stored = state
        .scoring()
        .latest_config()
        .await
        .map_err(|error| store_error(&error))?;
    let (version, document, saved) = match stored {
        Some(config) => (Some(config.version), config.document, true),
        None => (
            None,
            serde_json::to_value(default_config()).unwrap_or(Value::Null),
            false,
        ),
    };
    Ok(Json(json!({
        "version": version,
        "saved": saved,
        "config": document,
    }))
    .into_response())
}

async fn save_config(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<SaveQuery>,
    Json(config): Json<ScoringConfig>,
) -> Result<Response, CanonicalError> {
    let caller = admin(&state, &headers).await?;
    let version = store_config(&state, &caller, config, query.expected_version).await?;
    Ok(Json(json!({ "version": version })).into_response())
}

pub(crate) async fn store_config(
    state: &AppState,
    caller: &Caller,
    config: ScoringConfig,
    expected_version: Option<u64>,
) -> Result<u64, CanonicalError> {
    let mut config = ScoringConfig::parse(serde_json::to_value(&config).unwrap_or(Value::Null))
        .map_err(|error| config_error(&error))?;
    if config.scoring_version.is_none() {
        let latest = state
            .scoring()
            .latest_config()
            .await
            .map_err(|error| store_error(&error))?;
        let kept = latest
            .as_ref()
            .and_then(|stored| stored.document.get("scoring_version"))
            .and_then(Value::as_str)
            .unwrap_or(UNLABELLED_SCORING_VERSION);
        config.scoring_version = Some(kept.to_owned());
    }
    require_shared_factors(state, caller, &config).await?;
    let document = serde_json::to_value(&config).map_err(|error| {
        tracing::error!(%error, "a scoring config could not be encoded");
        ScoringApiError::internal()
    })?;
    state
        .scoring()
        .insert_config(&document, &caller.person.to_string(), expected_version)
        .await
        .map_err(|error| store_error(&error))
}

async fn require_shared_factors(
    state: &AppState,
    caller: &Caller,
    config: &ScoringConfig,
) -> Result<(), CanonicalError> {
    let (_, personal) = referenced_metrics(config);
    let ids = personal
        .iter()
        .map(|id| {
            DefinitionId::parse(id).map_err(|_| {
                ScoringApiError::invalid_field(
                    "config",
                    format!("personal metric `{id}` is not an id"),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    state
        .personal_metrics(*caller)
        .scoring_metrics(&ids)
        .await
        .map(|_| ())
        .map_err(|error| share_error(&error))
}

async fn recalculate(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<RecalculateRequest>,
) -> Result<Response, CanonicalError> {
    let caller = admin(&state, &headers).await?;
    let body = run_calculation(&state, caller, request).await?;
    Ok(Json(body).into_response())
}

pub(crate) async fn run_calculation(
    state: &AppState,
    caller: Caller,
    request: RecalculateRequest,
) -> Result<Value, CanonicalError> {
    let by = caller.person.to_string();
    run_calculation_by(state, caller, &by, request).await
}

pub(crate) async fn run_calculation_by(
    state: &AppState,
    caller: Caller,
    by: &str,
    request: RecalculateRequest,
) -> Result<Value, CanonicalError> {
    check_window(&request.from, &request.to).map_err(field("from"))?;
    let compare = match (&request.compare_from, &request.compare_to) {
        (None, None) => None,
        (Some(from), Some(to)) => {
            check_window(from, to).map_err(field("compare_from"))?;
            Some((from.clone(), to.clone()))
        }
        _ => {
            return Err(ScoringApiError::invalid_field(
                "compare_from",
                "compare_from and compare_to are set together".to_owned(),
            ));
        }
    };
    if let Some((from, to)) = &compare
        && window_days(&request.from, &request.to) != window_days(from, to)
    {
        return Err(ScoringApiError::invalid_field(
            "compare_from",
            "the comparison window has the same length as the scored window".to_owned(),
        ));
    }
    // INVARIANT: the permit lives until the run answers; it is what caps
    // concurrent scoring runs at MAX_CONCURRENT_RUNS.
    let _permit = Arc::clone(state.scoring_slots())
        .try_acquire_owned()
        .map_err(|_| {
            ScoringApiError::resource_exhausted(
                "a scoring run is in progress; try again when it ends",
            )
            .with_quota_violation("scoring runs", "concurrency limit reached")
            .create()
        })?;
    let (version, config) = load_config(state, request.config_version).await?;
    let (config, relabelled) = relabel(config, request.scoring_version.as_deref())?;
    let (now, prior) = readings(
        state,
        &caller,
        &config,
        &request.from,
        &request.to,
        compare.as_ref(),
    )
    .await?;
    let report = score(&config, &now, &prior);
    let roster_size = now.len();
    if report.scored == 0 {
        let reason = empty_reason(&config, &now);
        if request.dry_run {
            return Ok(json!({
                "dry_run": true,
                "published": false,
                "config_version": version,
                "scoring_version": config.label(),
                "roster_size": roster_size,
                "scored": 0,
                "reason": reason,
            }));
        }
        return Err(ScoringApiError::invalid_field("config", reason));
    }
    if request.dry_run {
        return Ok(dry_summary(&report, version, roster_size));
    }
    let version = if relabelled {
        Some(store_config(state, &caller, config, Some(version.unwrap_or(0))).await?)
    } else {
        version
    };
    let scored = report.scored;
    let id = Uuid::now_v7().to_string();
    let document = json!({
        "run_id": &id,
        "from": request.from,
        "to": request.to,
        "compare_from": compare.as_ref().map(|window| &window.0),
        "compare_to": compare.as_ref().map(|window| &window.1),
        "config_version": version,
        "roster_size": roster_size,
        "report": report,
    });
    state
        .scoring()
        .insert_run(&id, &document, by)
        .await
        .map_err(|error| store_error(&error))?;
    Ok(json!({
        "run_id": id,
        "config_version": version,
        "scoring_version": report.scoring_version,
        "roster_size": roster_size,
        "scored": scored,
    }))
}

fn relabel(
    config: ScoringConfig,
    requested: Option<&str>,
) -> Result<(ScoringConfig, bool), CanonicalError> {
    let Some(requested) = requested else {
        return Ok((config, false));
    };
    let mut wanted = config.clone();
    wanted.scoring_version = Some(requested.to_owned());
    let wanted = ScoringConfig::parse(serde_json::to_value(&wanted).unwrap_or(Value::Null))
        .map_err(|error| ScoringApiError::invalid_field("scoring_version", error.to_string()))?;
    let changed = wanted.label() != config.label();
    Ok((wanted, changed))
}

fn dry_summary(report: &Report, version: Option<u64>, roster_size: usize) -> Value {
    let mut counts = std::collections::BTreeMap::<String, u32>::new();
    for person in &report.people {
        let Some(id) = person.band_id.as_deref() else {
            continue;
        };
        *counts.entry(id.to_owned()).or_default() += 1;
    }
    json!({
        "dry_run": true,
        "published": false,
        "config_version": version,
        "scoring_version": report.scoring_version,
        "roster_size": roster_size,
        "scored": report.scored,
        "median": report.median,
        "bands": counts.into_iter().map(|(id, count)| json!({
            "id": id,
            "count": count,
        })).collect::<Vec<_>>(),
    })
}

fn window_days(from: &str, to: &str) -> Option<i64> {
    Some(days(canonical_date(from)?, canonical_date(to)?))
}

async fn read_scores(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<PersonQuery>,
) -> Result<Response, CanonicalError> {
    let _caller = caller(&state, &headers).await?;
    let stored = state
        .scoring()
        .latest_run()
        .await
        .map_err(|error| store_error(&error))?
        .ok_or_else(|| {
            ScoringApiError::missing("scoring", "no scoring run is published".to_owned())
        })?;
    let document: Value = stored.document;
    let mut report: Report =
        serde_json::from_value(document["report"].clone()).map_err(|error| {
            tracing::error!(%error, "a stored scoring run could not be read");
            ScoringApiError::internal()
        })?;
    if let Some(config) = run_config(&state, &document).await {
        fill_sources(&mut report, &config);
    }
    let visible = visible_ids(&state, &headers, &report).await?;
    let shown: HashSet<String> = report
        .people
        .iter()
        .filter(|person| person_visible(&person.id, &visible))
        .map(|person| person.id.clone())
        .collect();
    let report = view_for(&report, &shown);
    if let Some(person) = query.person.as_deref() {
        let person = PersonId::parse(person).ok_or_else(|| {
            ScoringApiError::invalid_field("person", "person is a person id".to_owned())
        })?;
        let in_run = report
            .people
            .iter()
            .any(|item| item.id == person.to_string());
        if !in_run {
            let header = HeaderValue::from_str(forwarded(&headers)?)
                .map_err(|_| ScoringApiError::forbidden("the caller could not be identified"))?;
            let allowed = state
                .identity()
                .visible(&header, &[person])
                .await
                .map_err(|error| identity_error(&error))?;
            if !allowed.contains(&person) {
                return Err(ScoringApiError::forbidden(
                    "the caller cannot see this person",
                ));
            }
            return Err(ScoringApiError::missing(
                "person",
                "this person is not in the run".to_owned(),
            ));
        }
        if !visible.contains(&person) {
            return Err(ScoringApiError::forbidden(
                "the caller cannot see this person",
            ));
        }
        let found = report
            .people
            .iter()
            .find(|item| item.id == person.to_string())
            .ok_or_else(|| {
                ScoringApiError::missing("person", "this person is not in the run".to_owned())
            })?;
        return Ok(Json(detail_json(&document, &report, found, &visible)).into_response());
    }
    Ok(Json(list_json(&document, &report, &visible)).into_response())
}

async fn run_config(state: &AppState, document: &Value) -> Option<ScoringConfig> {
    let Some(version) = document["config_version"].as_u64() else {
        let label = document["report"]["scoring_version"]
            .as_str()
            .unwrap_or(UNLABELLED_SCORING_VERSION);
        return (label == DEFAULT_SCORING_VERSION).then(default_config);
    };
    match state.scoring().config(version).await {
        Ok(Some(stored)) => ScoringConfig::parse(stored.document).ok(),
        Ok(None) => None,
        Err(error) => {
            tracing::warn!(%error, version, "the config of a scoring run could not be read");
            None
        }
    }
}

async fn load_config(
    state: &AppState,
    version: Option<u64>,
) -> Result<(Option<u64>, ScoringConfig), CanonicalError> {
    let stored = match version {
        Some(version) => state
            .scoring()
            .config(version)
            .await
            .map_err(|error| store_error(&error))?,
        None => state
            .scoring()
            .latest_config()
            .await
            .map_err(|error| store_error(&error))?,
    };
    let Some(stored) = stored else {
        if version.is_some() {
            return Err(ScoringApiError::missing(
                "config",
                "that scoring config version was not found".to_owned(),
            ));
        }
        return Ok((None, default_config()));
    };
    let config = ScoringConfig::parse(stored.document).map_err(|error| config_error(&error))?;
    Ok((Some(stored.version), config))
}

async fn readings(
    state: &AppState,
    caller: &Caller,
    config: &ScoringConfig,
    from: &str,
    to: &str,
    compare: Option<&(String, String)>,
) -> Result<
    (
        Vec<crate::domain::scoring::InputPerson>,
        Vec<crate::domain::scoring::InputPerson>,
    ),
    CanonicalError,
> {
    if let Some(PresetReadings { now, prior }) = state.preset_scores() {
        return Ok((now, prior));
    }
    let authorization = service_authorization(state).await?;
    let roster = state
        .identity()
        .tenant_people(Some(&authorization))
        .await
        .map_err(|error| identity_error(&error))?;
    let people: Vec<RosterPerson> = roster
        .iter()
        .map(|(id, name)| RosterPerson {
            id: id.to_string(),
            name: name.clone(),
        })
        .collect();
    let ids: Vec<PersonId> = roster.iter().map(|(id, _)| *id).collect();
    let now = read_window(
        state,
        caller,
        config,
        WindowRead {
            authorization: &authorization,
            roster: &people,
            ids: &ids,
            from,
            to,
        },
    )
    .await?;
    let prior = match compare {
        Some((from, to)) => {
            read_window(
                state,
                caller,
                config,
                WindowRead {
                    authorization: &authorization,
                    roster: &people,
                    ids: &ids,
                    from,
                    to,
                },
            )
            .await?
        }
        None => Vec::new(),
    };
    Ok((now, prior))
}

struct WindowRead<'a> {
    authorization: &'a str,
    roster: &'a [RosterPerson],
    ids: &'a [PersonId],
    from: &'a str,
    to: &'a str,
}

async fn read_window(
    state: &AppState,
    caller: &Caller,
    config: &ScoringConfig,
    window: WindowRead<'_>,
) -> Result<Vec<crate::domain::scoring::InputPerson>, CanonicalError> {
    let (builtin, personal) = referenced_metrics(config);
    let mut values = read_builtin(
        state,
        window.authorization,
        &builtin,
        &scored_builtin_keys(config),
        window.ids,
        window.from,
        window.to,
    )
    .await?;
    values
        .extend(read_personal(state, caller, &personal, window.ids, window.from, window.to).await?);
    Ok(assemble(config, window.roster, &values))
}

fn scored_builtin_keys(config: &ScoringConfig) -> HashSet<String> {
    config
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.factors)
        .filter_map(|factor| match &factor.source {
            FactorSource::Builtin { metric_key } => Some(metric_key.clone()),
            FactorSource::Personal { .. } => None,
        })
        .collect()
}

async fn read_builtin(
    state: &AppState,
    authorization: &str,
    keys: &[String],
    scored: &HashSet<String>,
    people: &[PersonId],
    from: &str,
    to: &str,
) -> Result<Vec<RawValue>, CanonicalError> {
    if keys.is_empty() || people.is_empty() {
        return Ok(Vec::new());
    }
    let base = state.analytics_url();
    if base.is_empty() {
        tracing::error!("analytics_url is empty, so a built-in factor cannot be read");
        return Err(CanonicalError::internal(
            "analytics_url is empty, so a built-in factor cannot be read",
        )
        .create());
    }
    let http = match insight_http_client::client_builder() {
        Ok(builder) => builder
            .timeout(ANALYTICS_TIMEOUT)
            .build()
            .map_err(|error| {
                tracing::error!(%error, "the analytics client could not be built");
                ScoringApiError::internal()
            })?,
        Err(error) => {
            tracing::error!(%error, "the analytics client could not be built");
            return Err(ScoringApiError::internal());
        }
    };
    let mut values = Vec::new();
    let inclusive_to = inclusive_end(to)?;
    for body in factor_requests(keys, people, from, &inclusive_to) {
        let response = http
            .post(format!("{base}/v1/metric-results"))
            .header(axum::http::header::AUTHORIZATION, authorization)
            .json(&body)
            .send()
            .await
            .map_err(|error| {
                tracing::error!(%error, "the analytics factor read did not connect");
                ScoringApiError::internal()
            })?;
        if !response.status().is_success() {
            let status = response.status();
            if status.is_client_error() {
                let body = response.text().await.unwrap_or_default();
                let detail = analytics_detail(status.as_u16(), &body);
                tracing::error!(status = %status, detail, "analytics refused the factor read");
                return Err(ScoringApiError::invalid_field("config", detail));
            }
            tracing::error!(status = %status, "analytics refused the factor read");
            return Err(ScoringApiError::internal());
        }
        let answer: Value = response.json().await.map_err(|error| {
            tracing::error!(%error, "the analytics factor read was not json");
            ScoringApiError::internal()
        })?;
        let rows = builtin_rows(&answer, scored).map_err(|failure| {
            tracing::error!(
                metric_key = failure.metric_key,
                code = failure.code,
                message = failure.message,
                "analytics could not compute a built-in factor"
            );
            CanonicalError::internal(format!(
                "analytics could not compute the built-in factor `{}`, so the run was not stored",
                failure.metric_key
            ))
            .create()
        })?;
        values.extend(rows);
    }
    Ok(values)
}

fn factor_requests(keys: &[String], people: &[PersonId], from: &str, to: &str) -> Vec<Value> {
    let mut bodies = Vec::new();
    for batch in people.chunks(PEOPLE_BATCH) {
        let ids: Vec<String> = batch.iter().map(ToString::to_string).collect();
        for metrics in keys.chunks(METRICS_BATCH) {
            bodies.push(json!({
                "entity": { "type": "person", "ids": ids },
                "period": { "from": from, "to": to },
                "metrics": metrics.iter().map(|key| json!({
                    "metric_key": key,
                    "views": [{ "view": "period" }],
                })).collect::<Vec<_>>(),
            }));
        }
    }
    bodies
}

#[derive(Debug)]
struct ViewFailure {
    metric_key: String,
    code: String,
    message: String,
}

fn builtin_rows(answer: &Value, scored: &HashSet<String>) -> Result<Vec<RawValue>, ViewFailure> {
    let mut values = Vec::new();
    let Some(metrics) = answer.get("metrics").and_then(Value::as_array) else {
        return Ok(values);
    };
    for metric in metrics {
        let Some(key) = metric.get("metric_key").and_then(Value::as_str) else {
            continue;
        };
        let Some(views) = metric.get("views").and_then(Value::as_array) else {
            continue;
        };
        for view in views {
            let kind = view.get("view").and_then(Value::as_str);
            if kind == Some("error") {
                let text = |field: &str| {
                    view.get(field)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                let failure = ViewFailure {
                    metric_key: key.to_owned(),
                    code: text("code"),
                    message: text("message"),
                };
                if scored.contains(key) {
                    return Err(failure);
                }
                tracing::warn!(
                    metric_key = failure.metric_key,
                    code = failure.code,
                    message = failure.message,
                    "analytics could not compute a context metric, so it stays empty"
                );
                continue;
            }
            if kind != Some("period") {
                continue;
            }
            let Some(rows) = view.get("values").and_then(Value::as_array) else {
                continue;
            };
            for row in rows {
                let Some(person) = row
                    .get("entity_id")
                    .and_then(Value::as_str)
                    .and_then(PersonId::parse)
                else {
                    continue;
                };
                let Some(value) = finite_number(row.get("value")) else {
                    continue;
                };
                values.push(RawValue {
                    person: person.to_string(),
                    key: format!("builtin:{key}"),
                    value,
                });
            }
        }
    }
    Ok(values)
}

async fn read_personal(
    state: &AppState,
    caller: &Caller,
    ids: &[String],
    people: &[PersonId],
    from: &str,
    to: &str,
) -> Result<Vec<RawValue>, CanonicalError> {
    if ids.is_empty() || people.is_empty() {
        return Ok(Vec::new());
    }
    let parsed: Vec<DefinitionId> = ids
        .iter()
        .map(|id| {
            DefinitionId::parse(id).map_err(|_| {
                ScoringApiError::invalid_field(
                    "config",
                    format!("personal metric `{id}` is not an id"),
                )
            })
        })
        .collect::<Result<_, _>>()?;
    let window = score_window(from, to)?;
    let personal = state.personal_metrics(*caller);
    let metrics = personal
        .scoring_metrics(&parsed)
        .await
        .map_err(|error| share_error(&error))?;
    let asked = Asked {
        persons: people.to_vec(),
        teams: Vec::<Team>::new(),
        window,
    };
    let mut values = Vec::new();
    for metric in &metrics {
        let read = personal
            .values(metric, &asked)
            .await
            .map_err(|error| personal_error(&error))?;
        for (person, number) in read.persons {
            let Some(number) = number.as_ref().and_then(number_f64) else {
                continue;
            };
            values.push(RawValue {
                person: person.to_string(),
                key: format!("personal:{}", metric.id),
                value: number,
            });
        }
    }
    Ok(values)
}

fn score_window(from: &str, to: &str) -> Result<Window, CanonicalError> {
    let spec = format!("{from}/{to}");
    let requested = WindowRequest::parse(Some(&spec), Some(false))
        .map_err(|error| ScoringApiError::invalid_field("from", error.to_string()))?;
    requested
        .resolve(chrono::Utc::now())
        .map_err(|error| ScoringApiError::invalid_field("from", error.to_string()))
}

fn number_f64(number: &serde_json::Number) -> Option<f64> {
    if let Some(value) = number.as_f64().filter(|value| value.is_finite()) {
        return Some(value);
    }
    number.as_i64().map(|value| {
        #[expect(clippy::cast_precision_loss)]
        {
            value as f64
        }
    })
}

fn check_window(from: &str, to: &str) -> Result<(), String> {
    let from = canonical_date(from).ok_or_else(|| "from is a date, YYYY-MM-DD".to_owned())?;
    let to = canonical_date(to).ok_or_else(|| "to is the day after the last day".to_owned())?;
    if from >= to {
        return Err("from is before to".to_owned());
    }
    if days(from, to) > MAX_WINDOW_DAYS {
        return Err("a window is at most 400 days".to_owned());
    }
    Ok(())
}

fn days(from: NaiveDate, to: NaiveDate) -> i64 {
    (to - from).num_days()
}

/// Analytics treats `period.to` as the last day. Personal metrics treat `to` as the day after it.
fn inclusive_end(exclusive: &str) -> Result<String, CanonicalError> {
    let date = canonical_date(exclusive).ok_or_else(|| {
        ScoringApiError::invalid_field("to", "to is the day after the last day".to_owned())
    })?;
    let last = date.pred_opt().ok_or_else(|| {
        ScoringApiError::invalid_field("to", "to is the day after the last day".to_owned())
    })?;
    Ok(last.format("%Y-%m-%d").to_string())
}

async fn visible_ids(
    state: &AppState,
    headers: &HeaderMap,
    report: &Report,
) -> Result<HashSet<PersonId>, CanonicalError> {
    let mut ids = Vec::new();
    for person in &report.people {
        if let Some(id) = PersonId::parse(&person.id) {
            ids.push(id);
        }
        if let Some(ahead) = &person.ahead
            && let Some(id) = PersonId::parse(&ahead.person_id)
        {
            ids.push(id);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    let header = HeaderValue::from_str(forwarded(headers)?)
        .map_err(|_| ScoringApiError::forbidden("the caller could not be identified"))?;
    state
        .identity()
        .visible(&header, &ids)
        .await
        .map_err(|error| identity_error(&error))
}

fn list_json(document: &Value, report: &Report, visible: &HashSet<PersonId>) -> Value {
    let people: Vec<Value> = report
        .people
        .iter()
        .filter(|person| person_visible(&person.id, visible))
        .map(|person| {
            json!({
                "person_id": person.id,
                "name": person.name,
                "scored": person.scored,
                "score": person.score,
                "band_id": person.band_id,
                "band_label": person.band_label,
                "rank": shown_rank(report, person.rank),
                "delta": person.change.as_ref().map(|change| change.total),
                "pillars": person.pillars.iter().map(|pillar| json!({
                    "id": pillar.id,
                    "points": pillar.points,
                    "level": pillar.level,
                    "band_id": pillar.band_id,
                    "band_label": pillar.band_label,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "run_id": document["run_id"].clone(),
        "from": document["from"],
        "to": document["to"],
        "compare_from": document["compare_from"],
        "compare_to": document["compare_to"],
        "scoring_version": report.scoring_version,
        "config_version": document["config_version"].clone(),
        "show_ranks": report.show_ranks,
        "scored": report.scored,
        "median": shown_rank(report, report.median),
        "pillars": report.pillars,
        "people": people,
    })
}

fn detail_json(
    document: &Value,
    report: &Report,
    person: &PersonReport,
    visible: &HashSet<PersonId>,
) -> Value {
    let ahead = person
        .ahead
        .as_ref()
        .filter(|item| item.person_id.is_empty() || person_visible(&item.person_id, visible));
    json!({
        "run_id": document["run_id"].clone(),
        "from": document["from"],
        "to": document["to"],
        "compare_from": document["compare_from"],
        "compare_to": document["compare_to"],
        "scoring_version": report.scoring_version,
        "config_version": document["config_version"].clone(),
        "show_ranks": report.show_ranks,
        "normalization": report.normalization,
        "winsor_low": report.winsor_low,
        "winsor_high": report.winsor_high,
        "scored": report.scored,
        "median": shown_optional(report.show_ranks, serde_json::to_value(report.median).unwrap_or(Value::Null)),
        "bands": report.bands,
        "person": person_body(person, ahead, report.show_ranks),
    })
}

fn person_body(person: &PersonReport, ahead: Option<&Ahead>, show_ranks: bool) -> Value {
    json!({
        "person_id": person.id,
        "name": person.name,
        "scored": person.scored,
        "score": person.score,
        "band_id": person.band_id,
        "band_label": person.band_label,
        "rank": show_ranks.then_some(person.rank).flatten(),
        "pillars": person.pillars.iter().map(|pillar| json!({
            "id": pillar.id,
            "label": pillar.label,
            "weight": pillar.weight,
            "points": pillar.points,
            "level": pillar.level,
            "band_id": pillar.band_id,
            "band_label": pillar.band_label,
            "factors": pillar.factors.iter().map(|factor| json!({
                "id": factor.id,
                "label": factor.label,
                "unit": factor.unit,
                "raw": factor.raw,
                "percentile": factor.percentile,
                "median": show_ranks.then_some(factor.median),
                "weight": factor.weight,
                "direction": factor.direction,
                "source": factor.source,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "change": person.change,
        "ahead": show_ranks.then_some(ahead).flatten(),
        "context": person.context,
    })
}

fn shown_rank<T: serde::Serialize>(report: &Report, value: T) -> Value {
    if report.show_ranks {
        serde_json::to_value(value).unwrap_or(Value::Null)
    } else {
        Value::Null
    }
}

fn shown_optional(show: bool, value: Value) -> Value {
    if show { value } else { Value::Null }
}

fn person_visible(id: &str, visible: &HashSet<PersonId>) -> bool {
    PersonId::parse(id).is_some_and(|person| visible.contains(&person))
}

fn finite_number(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    if let Some(number) = value.as_f64().filter(|number| number.is_finite()) {
        return Some(number);
    }
    if let Some(text) = value.as_str() {
        return text.parse::<f64>().ok().filter(|number| number.is_finite());
    }
    value.as_i64().map(|number| {
        #[expect(clippy::cast_precision_loss)]
        {
            number as f64
        }
    })
}

fn analytics_detail(status: u16, body: &str) -> String {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| value.get("detail").and_then(Value::as_str))
                .map(|text| text.chars().take(180).collect::<String>())
        })
        .unwrap_or_default();
    if message.is_empty() {
        format!("analytics refused a built-in factor ({status})")
    } else {
        format!("analytics refused a built-in factor ({status}): {message}")
    }
}

async fn service_authorization(state: &AppState) -> Result<String, CanonicalError> {
    let Some(service) = state.scoring_service() else {
        tracing::error!("scoring has no service credential, so it cannot read the tenant");
        return Err(CanonicalError::internal(
            "scoring has no service credential, so it cannot read the tenant",
        )
        .create());
    };
    service.bearer().await.map_err(|error| {
        tracing::error!(%error, "the scoring service token was not issued");
        ScoringApiError::internal()
    })
}

fn forwarded(headers: &HeaderMap) -> Result<&str, CanonicalError> {
    super::forwarded_authorization(headers)
        .ok_or_else(|| ScoringApiError::forbidden("the caller could not be identified"))
}

async fn caller(state: &AppState, headers: &HeaderMap) -> Result<Caller, CanonicalError> {
    super::caller(state, headers, || {
        ScoringApiError::forbidden("the caller could not be identified")
    })
    .await
}

async fn admin(state: &AppState, headers: &HeaderMap) -> Result<Caller, CanonicalError> {
    super::require_admin(state, headers, || {
        ScoringApiError::forbidden("admin role required for this operation")
    })
    .await
}

fn field(name: &'static str) -> impl Fn(String) -> CanonicalError {
    move |detail| ScoringApiError::invalid_field(name, detail)
}

fn config_error(error: &ConfigError) -> CanonicalError {
    ScoringApiError::invalid_field("config", error.to_string())
}

fn store_error(error: &StoreError) -> CanonicalError {
    if matches!(error, StoreError::Conflict) {
        return ScoringApiError::failed_precondition()
            .with_precondition_violation(
                "expected_version",
                "the scoring config version changed".to_owned(),
                "CONFLICT",
            )
            .with_override(Http::status_code(StatusCode::CONFLICT.as_u16()))
            .create();
    }
    tracing::error!(%error, "the scoring store failed");
    ScoringApiError::internal()
}

fn identity_error(error: &IdentityError) -> CanonicalError {
    if error.is_about_the_caller() {
        return ScoringApiError::forbidden("the caller could not be identified");
    }
    if matches!(error, IdentityError::Truncated) {
        return ScoringApiError::invalid_field(
            "roster",
            "the roster is larger than the scoring limit, so the run was not stored".to_owned(),
        );
    }
    tracing::error!(%error, "the identity service refused a scoring read");
    ScoringApiError::internal()
}

fn share_error(error: &ShareError) -> CanonicalError {
    match error {
        ShareError::Missing(_) | ShareError::NotEveryone(_) => {
            ScoringApiError::invalid_field("config", error.to_string())
        }
        ShareError::Store(error) => {
            tracing::error!(%error, "a personal factor grant could not be read");
            ScoringApiError::internal()
        }
    }
}

fn personal_error(error: &CustomError) -> CanonicalError {
    if error.is_about_the_caller() {
        return ScoringApiError::invalid_field("config", error.to_string());
    }
    tracing::error!(%error, "a personal factor could not be read");
    ScoringApiError::internal()
}

trait Internal {
    fn internal() -> CanonicalError;
    fn forbidden(detail: &str) -> CanonicalError;
}

impl Internal for ScoringApiError {
    fn internal() -> CanonicalError {
        CanonicalError::internal("the scoring request could not be completed").create()
    }

    fn forbidden(detail: &str) -> CanonicalError {
        Self::permission_denied().with_reason(detail).create()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use serde_json::Value;
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::register_routes;
    use crate::api::AppState;
    use crate::chat::ChatClient;
    use crate::domain::query::metric_query::{MetricRunner, People};
    use crate::domain::scoring::{InputPerson, PresetReadings};
    use crate::store::catalog::Catalog;
    use crate::store::definitions::memory::MemoryDefinitions;
    use crate::store::identity::IdentityClient;
    use toolkit::api::OpenApiRegistryImpl;

    const MANAGER: &str = "00000000-0000-4000-8000-000000000001";
    const REPORT: &str = "00000000-0000-4000-8000-000000000002";
    const INDIRECT: &str = "00000000-0000-4000-8000-000000000003";
    const STRANGER: &str = "00000000-0000-4000-8000-000000000004";

    fn input(id: &str, value: f64) -> InputPerson {
        let mut factors = BTreeMap::new();
        factors.insert("friction".to_owned(), value);
        InputPerson {
            id: id.to_owned(),
            name: id.to_owned(),
            factors,
            context: BTreeMap::new(),
        }
    }

    fn state() -> AppState {
        let manager = Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil());
        let stranger = Uuid::parse_str(STRANGER).unwrap_or(Uuid::nil());
        AppState::new(
            MetricRunner::new(
                insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                    "http://clickhouse.invalid",
                    "insight",
                )),
                People::new("identity"),
            ),
            Arc::new(MemoryDefinitions::new()),
            ChatClient::keyless(),
            IdentityClient::admin(manager).with_strangers(&[stranger]),
            crate::api::Datasets::offline("http://offline.invalid"),
            Catalog::fixed(Vec::new()),
        )
        .with_preset_scores(PresetReadings {
            now: vec![
                input(MANAGER, 1.0),
                input(REPORT, 2.0),
                input(INDIRECT, 3.0),
                input(STRANGER, 4.0),
            ],
            prior: vec![
                input(MANAGER, 1.0),
                input(REPORT, 2.0),
                input(INDIRECT, 3.0),
                input(STRANGER, 4.0),
            ],
        })
    }

    async fn send(
        app: axum::Router,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        send_as(app, method, uri, body, MANAGER).await
    }

    async fn send_as(
        app: axum::Router,
        method: &str,
        uri: &str,
        body: Option<Value>,
        bearer: &str,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {bearer}"))
            .body(Body::from(
                body.map(|value| value.to_string()).unwrap_or_default(),
            ))
            .unwrap_or_else(|error| panic!("request builds: {error}"));
        let response = app
            .oneshot(request)
            .await
            .unwrap_or_else(|error| panic!("response: {error}"));
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap_or_else(|error| panic!("body: {error}"));
        let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, parsed)
    }

    #[tokio::test]
    async fn the_list_keeps_only_people_identity_marks_visible() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );
        let config = sample(2, 100);
        let (status, _) = send(app.clone(), "PUT", "/v1/scoring/config", Some(config)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, created) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(serde_json::json!({
                "from": "2026-06-06",
                "to": "2026-07-06",
                "compare_from": "2026-05-07",
                "compare_to": "2026-06-06",
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert!(created["scored"].as_u64().unwrap_or(0) >= 1);

        let (status, list) = send(app.clone(), "GET", "/v1/scoring", None).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        let empty = Vec::new();
        let ids: Vec<&str> = list["people"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .filter_map(|person| person["person_id"].as_str())
            .collect();
        assert!(ids.contains(&REPORT), "{ids:?}");
        assert!(ids.contains(&INDIRECT), "{ids:?}");
        assert!(!ids.contains(&STRANGER), "{ids:?}");
        assert_eq!(list["scored"], 3, "the count is the visible roster: {list}");
        assert_eq!(list["people"].as_array().map(Vec::len), Some(3));

        let (hidden, _) = send(
            app.clone(),
            "GET",
            &format!("/v1/scoring?person={STRANGER}"),
            None,
        )
        .await;
        assert_eq!(hidden, StatusCode::FORBIDDEN);
        let (shown, detail) = send(
            app.clone(),
            "GET",
            &format!("/v1/scoring?person={REPORT}"),
            None,
        )
        .await;
        assert_eq!(shown, StatusCode::OK, "{detail}");
        assert_eq!(detail["person"]["person_id"], REPORT);
        assert_eq!(detail["scored"], 3, "{detail}");
        assert_eq!(detail["person"]["ahead"]["person_id"], INDIRECT);
        assert!(
            detail["person"]["ahead"]["gap"].as_i64().unwrap_or(0) > 0,
            "{detail}"
        );
        assert!(
            detail["person"]["change"]["from_team"].is_null(),
            "{detail}"
        );
        assert!(detail["person"]["change"]["from_you"].is_null(), "{detail}");

        let (shown, best) = send(
            app.clone(),
            "GET",
            &format!("/v1/scoring?person={INDIRECT}"),
            None,
        )
        .await;
        assert_eq!(shown, StatusCode::OK, "{best}");
        assert_eq!(best["person"]["rank"], 1);
        assert!(best["person"]["ahead"].is_null(), "{best}");
        assert!(!best.to_string().contains(STRANGER), "{best}");
        let (missing, _) = send(
            app,
            "GET",
            "/v1/scoring?person=00000000-0000-4000-8000-000000000099",
            None,
        )
        .await;
        assert_eq!(missing, StatusCode::NOT_FOUND);
    }

    fn labelled(version: &str) -> Value {
        let mut config = sample(2, 100);
        config["scoring_version"] = Value::from(version);
        config
    }

    fn window(extra: Value) -> Value {
        let mut body = serde_json::json!({"from": "2026-06-06", "to": "2026-07-06"});
        if let (Some(body), Value::Object(extra)) = (body.as_object_mut(), extra) {
            body.extend(extra);
        }
        body
    }

    async fn current_config(app: axum::Router) -> Value {
        let (status, body) = send(app, "GET", "/v1/scoring/config", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    #[tokio::test]
    async fn a_save_without_a_scoring_version_keeps_the_last_one() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );

        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            current_config(app.clone()).await["config"]["scoring_version"],
            "1.0"
        );

        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(labelled("2.0")),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let read = current_config(app).await;
        assert_eq!(read["version"], 3, "{read}");
        assert_eq!(read["config"]["scoring_version"], "2.0", "{read}");
    }

    #[tokio::test]
    async fn a_run_with_a_new_scoring_version_saves_a_new_config_version() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, run) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(window(serde_json::json!({"scoring_version": " 2.1 "}))),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["config_version"], 2, "{run}");
        assert_eq!(run["scoring_version"], "2.1", "{run}");
        let read = current_config(app.clone()).await;
        assert_eq!(read["version"], 2, "{read}");
        assert_eq!(read["config"]["scoring_version"], "2.1", "{read}");
        assert_eq!(read["config"]["pillars"][0]["id"], "flow", "{read}");

        let (status, list) = send(app.clone(), "GET", "/v1/scoring", None).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["scoring_version"], "2.1", "{list}");
        assert_eq!(list["config_version"], 2, "{list}");
        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(detail["scoring_version"], "2.1", "{detail}");
        assert_eq!(detail["config_version"], 2, "{detail}");
        assert_eq!(detail["winsor_low"], 0, "{detail}");
        assert_eq!(detail["winsor_high"], 100, "{detail}");
        let factor = &detail["person"]["pillars"][0]["factors"][0];
        assert_eq!(factor["weight"], 100, "{detail}");
        assert_eq!(factor["direction"], "higher_is_better", "{detail}");
        assert_eq!(
            factor["source"],
            serde_json::json!({"kind": "builtin", "metric_key": "git.review_wait_share"}),
            "{detail}"
        );
    }

    #[tokio::test]
    async fn a_run_saved_without_metric_sources_takes_them_from_its_config() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, run) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(window(serde_json::json!({}))),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{run}");

        let Ok(Some(stored)) = state.scoring().latest_run().await else {
            panic!("the run should be stored");
        };
        let mut old = stored.document.clone();
        if let Some(people) = old["report"]["people"].as_array_mut() {
            for person in people {
                for pillar in person["pillars"].as_array_mut().into_iter().flatten() {
                    for factor in pillar["factors"].as_array_mut().into_iter().flatten() {
                        if let Some(factor) = factor.as_object_mut() {
                            factor.remove("source");
                        }
                    }
                }
            }
        }
        let inserted = state.scoring().insert_run("old-run", &old, MANAGER).await;
        assert!(inserted.is_ok(), "{inserted:?}");

        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(
            detail["person"]["pillars"][0]["factors"][0]["source"],
            serde_json::json!({"kind": "builtin", "metric_key": "git.review_wait_share"}),
            "{detail}"
        );
    }

    #[tokio::test]
    async fn a_run_with_the_same_scoring_version_saves_no_config() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(labelled("1.4")),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, run) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(window(serde_json::json!({"scoring_version": "1.4"}))),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["config_version"], 1, "{run}");
        assert_eq!(run["scoring_version"], "1.4", "{run}");
        assert_eq!(current_config(app).await["version"], 1);
    }

    #[tokio::test]
    async fn a_dry_run_with_a_new_scoring_version_saves_nothing() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, preview) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(window(
                serde_json::json!({"scoring_version": "3.0", "dry_run": true}),
            )),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["scoring_version"], "3.0", "{preview}");
        let read = current_config(app).await;
        assert_eq!(read["version"], 1, "{read}");
        assert_eq!(read["config"]["scoring_version"], "1.0", "{read}");
    }

    #[tokio::test]
    async fn a_new_scoring_version_does_not_bury_a_newer_config() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(labelled("1.5")),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, run) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(window(
                serde_json::json!({"config_version": 1, "scoring_version": "2.0"}),
            )),
        )
        .await;

        assert_eq!(status, StatusCode::CONFLICT, "{run}");
        let read = current_config(app.clone()).await;
        assert_eq!(read["version"], 2, "{read}");
        assert_eq!(read["config"]["scoring_version"], "1.5", "{read}");
        let (status, missing) = send(app, "GET", "/v1/scoring", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    }

    #[tokio::test]
    async fn a_run_with_a_blank_scoring_version_is_refused() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, body) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(window(serde_json::json!({"scoring_version": "  "}))),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(current_config(app).await["version"], 1);
    }

    fn sample(min_peers: u32, winsor_high: u8) -> Value {
        serde_json::json!({
            "notes": "",
            "show_ranks": true,
            "normalization": "org_relative",
            "decomposition": "shapley",
            "winsor_low": 0,
            "winsor_high": winsor_high,
            "min_factors": 1,
            "min_peers": min_peers,
            "bands": [
                {"id": "building", "label": "Building", "min": 0},
                {"id": "solid", "label": "Solid", "min": 50}
            ],
            "pillars": [{
                "id": "flow",
                "label": "Flow",
                "weight": 100,
                "factors": [{
                    "id": "friction",
                    "label": "Review wait",
                    "source": {"kind": "builtin", "metric_key": "git.review_wait_share"},
                    "direction": "higher_is_better",
                    "weight": 100
                }]
            }],
            "context": []
        })
    }

    #[tokio::test]
    async fn a_member_cannot_save_or_recalculate() {
        let report = Uuid::parse_str(REPORT).unwrap_or(Uuid::nil());
        let manager = Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil());
        let stranger = Uuid::parse_str(STRANGER).unwrap_or(Uuid::nil());
        let identity = IdentityClient::admin(manager)
            .with_members(&[report])
            .with_strangers(&[stranger]);
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(member_state(identity)),
        );
        let (status, _) = send_as(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
            REPORT,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = send_as(
            app,
            "POST",
            "/v1/scoring/runs",
            Some(serde_json::json!({"from": "2026-06-06", "to": "2026-07-06"})),
            REPORT,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn a_private_personal_metric_is_refused_and_a_bad_winsor_is_refused() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );
        let (status, body) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 101)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let mut personal = sample(2, 100);
        personal["pillars"][0]["factors"][0]["source"] = serde_json::json!({
            "kind": "personal",
            "metric_id": "personal-private"
        });
        let (status, body) = send(app, "PUT", "/v1/scoring/config", Some(personal)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body.to_string().contains("not shared with everyone")
                || body.to_string().contains("was not found"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn an_unexpected_config_version_is_a_conflict_and_a_dry_run_is_not_stored() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );
        let (status, saved) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        let (status, again) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config?expected_version=9",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{again}");

        let (status, preview) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(serde_json::json!({
                "from": "2026-06-06",
                "to": "2026-07-06",
                "dry_run": true,
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["published"], false);
        assert!(
            preview["roster_size"].as_u64().unwrap_or(0) >= 1,
            "{preview}"
        );
        let (status, missing) = send(app, "GET", "/v1/scoring", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    }

    fn day(raw: &str) -> chrono::NaiveDate {
        chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
            .unwrap_or_else(|error| panic!("{raw}: {error}"))
    }

    fn engineer(id: &str, value: f64) -> InputPerson {
        let factors = [
            "closed",
            "bugs",
            "merged",
            "merge_rate",
            "stale",
            "reopened",
            "reviews",
            "comments",
            "logged_time",
            "ai_days",
        ]
        .into_iter()
        .map(|factor| (factor.to_owned(), value))
        .collect();
        InputPerson {
            id: id.to_owned(),
            name: id.to_owned(),
            factors,
            context: BTreeMap::new(),
        }
    }

    async fn latest_run(state: &AppState) -> crate::store::scoring::StoredRun {
        state
            .scoring()
            .latest_run()
            .await
            .unwrap_or_else(|error| panic!("latest run: {error}"))
            .unwrap_or_else(|| panic!("a run is stored"))
    }

    async fn source_of_an_old_default_run(label: &str) -> Value {
        let readings = |value: f64| {
            vec![
                engineer(MANAGER, value),
                engineer(REPORT, value + 1.0),
                engineer(INDIRECT, value + 2.0),
                engineer(STRANGER, value + 3.0),
            ]
        };
        let state = Arc::new(state().with_preset_scores(PresetReadings {
            now: readings(2.0),
            prior: readings(1.0),
        }));
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let ran = crate::api::scoring_nightly::run_nightly(&state, day("2026-12-03")).await;
        assert!(ran.is_ok(), "{ran:?}");
        let mut old = latest_run(&state).await.document;
        old["report"]["scoring_version"] = Value::from(label);
        for person in old["report"]["people"].as_array_mut().into_iter().flatten() {
            for pillar in person["pillars"].as_array_mut().into_iter().flatten() {
                for factor in pillar["factors"].as_array_mut().into_iter().flatten() {
                    if let Some(factor) = factor.as_object_mut() {
                        factor.remove("source");
                    }
                }
            }
        }
        let inserted = state.scoring().insert_run("old-run", &old, MANAGER).await;
        assert!(inserted.is_ok(), "{inserted:?}");

        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        detail["person"]["pillars"][0]["factors"][0]["source"].clone()
    }

    #[tokio::test]
    async fn a_run_of_the_current_default_takes_its_sources_from_the_default() {
        let source = source_of_an_old_default_run("2.0").await;

        assert_eq!(
            source,
            serde_json::json!({"kind": "builtin", "metric_key": "tasks.closed_task"})
        );
    }

    #[tokio::test]
    async fn a_run_of_an_older_default_takes_no_sources_from_the_current_default() {
        let source = source_of_an_old_default_run("1.0").await;

        assert!(source.is_null(), "{source}");
    }

    #[tokio::test]
    async fn a_nightly_run_is_stored_by_system() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let (status, _) = send(app, "PUT", "/v1/scoring/config", Some(sample(2, 100))).await;
        assert_eq!(status, StatusCode::OK);

        let ran = crate::api::scoring_nightly::run_nightly(&state, day("2026-12-03")).await;

        assert!(ran.is_ok(), "{ran:?}");
        let run = latest_run(&state).await;
        assert_eq!(run.created_by, "system");
        assert_eq!(run.document["from"], "2026-09-04");
        assert_eq!(run.document["to"], "2026-12-03");
        assert_eq!(run.document["compare_from"], "2026-06-06");
        assert_eq!(run.document["compare_to"], "2026-09-04");
    }

    #[tokio::test]
    async fn a_nightly_run_without_a_saved_config_uses_the_default() {
        let readings = |value: f64| {
            vec![
                engineer(MANAGER, value),
                engineer(REPORT, value + 1.0),
                engineer(INDIRECT, value + 2.0),
                engineer(STRANGER, value + 3.0),
            ]
        };
        let state = state().with_preset_scores(PresetReadings {
            now: readings(2.0),
            prior: readings(1.0),
        });

        let ran = crate::api::scoring_nightly::run_nightly(&state, day("2026-12-03")).await;

        assert!(ran.is_ok(), "{ran:?}");
        let run = latest_run(&state).await;
        assert_eq!(run.document["config_version"], Value::Null);
        let pillars: Vec<&str> = run.document["report"]["pillars"]
            .as_array()
            .map(|pillars| {
                pillars
                    .iter()
                    .filter_map(|pillar| pillar["id"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(pillars, ["delivery", "quality", "engagement"]);
    }

    #[tokio::test]
    async fn a_nightly_run_waits_while_another_run_holds_the_slot() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let (status, _) = send(app, "PUT", "/v1/scoring/config", Some(sample(2, 100))).await;
        assert_eq!(status, StatusCode::OK);
        let held = Arc::clone(state.scoring_slots()).try_acquire_owned();
        assert!(held.is_ok());

        let ran = crate::api::scoring_nightly::run_nightly(&state, day("2026-12-03")).await;

        let Err(error) = ran else {
            panic!("the run should wait for the slot");
        };
        let status = axum::response::IntoResponse::into_response(error).status();
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert!(
            state.scoring().latest_run().await.ok().flatten().is_none(),
            "no run is stored"
        );
    }

    #[tokio::test]
    async fn a_run_is_refused_while_another_run_holds_the_slot() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let run = serde_json::json!({"from": "2026-06-06", "to": "2026-07-06", "dry_run": true});
        let held = Arc::clone(state.scoring_slots()).try_acquire_owned();
        assert!(held.is_ok());

        let (status, body) = send(app.clone(), "POST", "/v1/scoring/runs", Some(run.clone())).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");

        drop(held);
        let (status, body) = send(app, "POST", "/v1/scoring/runs", Some(run)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[tokio::test]
    async fn an_empty_run_and_an_unequal_window_are_not_published() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(5, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, body) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(serde_json::json!({"from": "2026-06-06", "to": "2026-07-06"})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, unequal) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(serde_json::json!({
                "from": "2026-06-06",
                "to": "2026-07-06",
                "compare_from": "2026-06-01",
                "compare_to": "2026-06-06",
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unequal}");
        let (status, missing) = send(app, "GET", "/v1/scoring", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    }

    #[test]
    fn builtin_rows_accept_a_canonical_person_id_and_a_numeric_string() {
        let answer = serde_json::json!({
            "metrics": [{
                "metric_key": "git.commits",
                "views": [{
                    "view": "period",
                    "values": [
                        {"entity_id": "AAAAAAAA-0000-4000-8000-000000000001", "value": "3"},
                        {"entity_id": "not-a-person", "value": 1}
                    ]
                }]
            }]
        });
        let scored = std::collections::HashSet::from(["git.commits".to_owned()]);
        let rows = super::builtin_rows(&answer, &scored).unwrap_or_default();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].value.to_bits(), 3.0_f64.to_bits());
        assert_eq!(
            super::inclusive_end("2026-07-06").ok().as_deref(),
            Some("2026-07-05")
        );
        assert!(super::check_window("2026-06-06", "2026-07-06").is_ok());
        assert!(super::check_window("2026-01-01", "2027-03-01").is_err());
    }

    #[test]
    fn each_factor_read_asks_for_at_most_50_metrics_and_1000_people() {
        let keys: Vec<String> = (0..96).map(|index| format!("git.m{index}")).collect();
        let people: Vec<super::PersonId> = (0..1001_u128)
            .map(|index| super::PersonId::new(Uuid::from_u128(index + 1)))
            .collect();

        let bodies = super::factor_requests(&keys, &people, "2026-06-06", "2026-07-05");

        assert_eq!(bodies.len(), 4);
        let mut asked = Vec::new();
        for body in &bodies {
            let metrics = body["metrics"].as_array().map_or(0, Vec::len);
            let ids = body["entity"]["ids"].as_array().map_or(0, Vec::len);
            assert!((1..=50).contains(&metrics), "{metrics} metrics");
            assert!((1..=1000).contains(&ids), "{ids} people");
            asked.push((metrics, ids));
        }
        assert_eq!(
            asked
                .iter()
                .map(|(metrics, ids)| metrics * ids)
                .sum::<usize>(),
            96 * 1001
        );
    }

    #[test]
    fn an_error_view_refuses_the_factor_read_and_names_the_metric() {
        let answer = serde_json::json!({
            "metrics": [
                {
                    "metric_key": "git.commits",
                    "views": [{
                        "view": "period",
                        "values": [{"entity_id": MANAGER, "value": 3}]
                    }]
                },
                {
                    "metric_key": "git.review_wait_share",
                    "views": [{
                        "view": "error",
                        "code": "QUERY_TIMEOUT",
                        "message": "This metric needed too many resources to compute."
                    }]
                }
            ]
        });

        let scored = std::collections::HashSet::from([
            "git.commits".to_owned(),
            "git.review_wait_share".to_owned(),
        ]);

        let Err(failure) = super::builtin_rows(&answer, &scored) else {
            panic!("an error view should refuse the read");
        };

        assert_eq!(failure.metric_key, "git.review_wait_share");
        assert_eq!(failure.code, "QUERY_TIMEOUT");
    }

    #[test]
    fn an_error_view_on_a_context_metric_keeps_the_factor_rows() {
        let answer = serde_json::json!({
            "metrics": [
                {
                    "metric_key": "git.commits",
                    "views": [{
                        "view": "period",
                        "values": [{"entity_id": MANAGER, "value": 3}]
                    }]
                },
                {
                    "metric_key": "ai.prs_total",
                    "views": [{"view": "error", "code": "QUERY_FAILED", "message": ""}]
                }
            ]
        });
        let scored = std::collections::HashSet::from(["git.commits".to_owned()]);

        let rows = super::builtin_rows(&answer, &scored);

        assert_eq!(rows.map(|rows| rows.len()).ok(), Some(1));
    }

    fn member_state(identity: IdentityClient) -> AppState {
        AppState::new(
            MetricRunner::new(
                insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                    "http://clickhouse.invalid",
                    "insight",
                )),
                People::new("identity"),
            ),
            Arc::new(MemoryDefinitions::new()),
            ChatClient::keyless(),
            identity,
            crate::api::Datasets::offline("http://offline.invalid"),
            Catalog::fixed(Vec::new()),
        )
        .with_preset_scores(PresetReadings {
            now: vec![input(MANAGER, 1.0), input(REPORT, 2.0)],
            prior: Vec::new(),
        })
    }
}
