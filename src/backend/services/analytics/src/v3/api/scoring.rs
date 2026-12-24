use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use authenticator_sdk::Bearer;
use axum::Json;
use axum::Router;
use axum::extract::{Extension, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use insight_audit::{Action, Target};
use serde::Deserialize;
use serde_json::{Value, json};
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::{CanonicalError, Http, resource_error};
use uuid::Uuid;

use super::AppState;
use super::audit::{Audit, SCORING_CONFIG, SCORING_RUN};
use super::errors::ApiErrors;
use crate::v3::domain::access::{Caller, PersonId, TenantId};
use crate::v3::domain::definition::DefinitionId;
use crate::v3::domain::personal::values::ShareError;
use crate::v3::domain::personal::values::{Asked, Team};
use crate::v3::domain::query::time_window::{Window, WindowRequest, canonical_date};
use crate::v3::domain::scoring::assemble::{
    NoSourceRows, RawValue, RosterPerson, assemble_by_role, roster_of,
};
use crate::v3::domain::scoring::calculate::{
    PersonReport, Report, no_value_from_builtin, personal_no_value, view_for,
};
use crate::v3::domain::scoring::publish::{
    PlannedRun, PreparedRun, ReportChoice, main_role_id, select_report,
};
use crate::v3::domain::scoring::roles::{MainRoleRule, PersonRole};
use crate::v3::domain::scoring::{
    ConfigError, Formula, IC_ROLE_ID, InputPerson, MANAGER_ROLE_ID, MetricSource, NoValue,
    default_formula, less_is_better_builtins, referenced_metrics,
};
use crate::v3::domain::surfaces::CustomError;
use crate::v3::store::identity::IdentityError;
use crate::v3::store::scoring::{EncodedRun, StoreError};
use crate::v3::store::scoring_catalog::RoleRecord;

const ANALYTICS_TIMEOUT: Duration = Duration::from_secs(30);
const PEOPLE_BATCH: usize = 1000;
const METRICS_BATCH: usize = 50;
const SOURCE_PRESENCE: &str = "source_presence";
pub(crate) const MAX_CONCURRENT_RUNS: usize = 1;

pub(crate) struct ScoringService {
    client: authenticator_sdk::ServiceTokenClient,
}

impl std::fmt::Debug for ScoringService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScoringService")
            .finish_non_exhaustive()
    }
}

impl ScoringService {
    pub(crate) fn open(
        name: &str,
        key_path: &std::path::Path,
        endpoint: &str,
    ) -> Result<Self, CanonicalError> {
        let client =
            authenticator_sdk::ServiceTokenClient::from_key_file(name, key_path, endpoint)?;

        Ok(Self { client })
    }

    // SAFETY: the token names the tenant the run scores, so the run reads that
    // tenant's people and values only.
    async fn bearer(&self, tenant: TenantId) -> Result<Bearer, CanonicalError> {
        let context = toolkit_security::SecurityContext::builder()
            .subject_id(Uuid::now_v7())
            .subject_tenant_id(tenant.uuid())
            .build()
            .map_err(|error| CanonicalError::internal(error.to_string()).create())?;

        Bearer::service(&self.client, &context).await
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

impl toolkit::api::api_dto::RequestApiDto for Formula {}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecalculateRequest {}

#[derive(Debug, Deserialize)]
struct SaveQuery {
    #[serde(default)]
    expected_version: Option<u64>,
    #[serde(default)]
    role: Option<String>,
}

impl toolkit::api::api_dto::RequestApiDto for RecalculateRequest {}

#[derive(Debug, Deserialize)]
struct PersonQuery {
    person: Option<String>,
    role: Option<String>,
}

pub(crate) fn register_routes(
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: &Arc<AppState>,
) -> Router {
    let read = OperationBuilder::get("/v1/scoring")
        .operation_id("insight_v3_core.scoring.read")
        .summary("Read the latest scoring run for the people the caller can see")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(
            ParamSpec::query("person")
                .description("One person id. Omit it for the list of everyone the caller can see."),
        )
        .param(
            ParamSpec::query("role")
                .description("One role id. Omit it for each person's main role."),
        )
        .json_response(
            StatusCode::OK,
            "The latest run: a list, or one person's score when `person` is set. A live role with no report answers 200 with no rows. An unknown role answers 404. A profile with no score has `formula_version` null, `bands` empty and `median` null. `engine_version` is the version of the scoring logic that made the run. A run that does not store it answers null",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_500(openapi)
        .handler(read_scores)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let config = OperationBuilder::get("/v1/scoring/config")
        .operation_id("insight_v3_core.scoring.config")
        .summary("Read the latest scoring config, or the built-in default when none is saved")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(
            ParamSpec::query("role")
                .description("One role id. Omit it for the individual contributor role."),
        )
        .json_response(StatusCode::OK, "The config and its version")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_500(openapi)
        .handler(read_config)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let save = OperationBuilder::put("/v1/scoring/config")
        .operation_id("insight_v3_core.scoring.config.put")
        .summary("Save a new scoring config version. Older versions stay as they were")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(
            ParamSpec::query("role")
                .description("One role id. Omit it to save for the individual contributor role."),
        )
        .param(
            ParamSpec::query("expected_version")
                .param_type("integer")
                .description(
                    "The version the caller read last. The save is refused with 409 when a newer one exists.",
                ),
        )
        .json_request::<Formula>(openapi, "The scoring formula")
        .json_response(StatusCode::OK, "The new version number")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_409(openapi)
        .error_500(openapi)
        .handler(save_config)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let run = OperationBuilder::post("/v1/scoring/runs")
        .operation_id("insight_v3_core.scoring.runs")
        .summary("Calculate a new scoring run for a window. Earlier runs stay as they were")
        .authenticated()
        .no_license_required()
        .exposed()
        .json_request::<RecalculateRequest>(openapi, "The window and an optional config version")
        .json_response(
            StatusCode::OK,
            "The new run id and how many people were scored",
        )
        .error_400(openapi)
        .error_401(openapi)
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
    auth: crate::v3::api::Authenticated,
    Query(query): Query<SaveQuery>,
) -> Result<Response, CanonicalError> {
    let caller = caller(&state, &auth).await?;
    let role_id = asked_role(query.role.as_deref())?;
    let stored = state
        .of(caller.tenant)
        .scoring()
        .latest_config(role_id)
        .await
        .map_err(|error| store_error(&error))?;
    let (version, document, saved) = match stored {
        Some(config) => (Some(config.version), config.document, true),
        None => (
            None,
            serde_json::to_value(default_formula()).unwrap_or(Value::Null),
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
    auth: crate::v3::api::Authenticated,
    Query(query): Query<SaveQuery>,
    Json(config): Json<Formula>,
) -> Result<Response, CanonicalError> {
    let caller = admin(&state, &auth).await?;
    let role_id = asked_role(query.role.as_deref())?;
    let version = store_config(&state, &caller, role_id, config, query.expected_version).await?;
    audit_config(&Audit::of_request(&state, &auth, caller), role_id, version);
    Ok(Json(json!({ "version": version })).into_response())
}

pub(crate) async fn store_config(
    state: &AppState,
    caller: &Caller,
    role_id: Uuid,
    config: Formula,
    expected_version: Option<u64>,
) -> Result<u64, CanonicalError> {
    let config = Formula::parse(serde_json::to_value(&config).unwrap_or(Value::Null))
        .map_err(|error| config_error(&error))?;
    require_shared_factors(state, caller, &config).await?;
    let document = serde_json::to_value(&config).map_err(|error| {
        tracing::error!(%error, "a scoring config could not be encoded");
        ScoringApiError::internal()
    })?;
    let formula_id = Uuid::parse_str(&config.id).map_err(|error| {
        tracing::error!(%error, "a parsed scoring config has no formula id");
        ScoringApiError::internal()
    })?;
    state
        .of(caller.tenant)
        .scoring()
        .insert_config(
            role_id,
            formula_id,
            &document,
            &caller.person.to_string(),
            expected_version,
        )
        .await
        .map_err(|error| store_error(&error))
}

async fn require_shared_factors(
    state: &AppState,
    caller: &Caller,
    config: &Formula,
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
        .of(caller.tenant)
        .personal_metrics(*caller)
        .scoring_metrics(&ids)
        .await
        .map(|_| ())
        .map_err(|error| share_error(&error))
}

async fn recalculate(
    Extension(state): Extension<Arc<AppState>>,
    auth: crate::v3::api::Authenticated,
    Json(body): Json<Value>,
) -> Result<Response, CanonicalError> {
    let caller = admin(&state, &auth).await?;
    if body.as_object().is_some_and(|object| !object.is_empty()) {
        return Err(ScoringApiError::invalid_field(
            "from",
            "a scoring run has no window".to_owned(),
        ));
    }
    let body = run_calculation(&state, caller).await?;
    audit_run(&Audit::of_request(&state, &auth, caller), &body);
    Ok(Json(body).into_response())
}

pub(crate) fn audit_config(audit: &Audit<'_>, role_id: Uuid, version: u64) {
    audit.emit(
        Action::ScoringConfigSaved,
        Target::new(SCORING_CONFIG, role_id.to_string()),
        json!({ "version": version }),
    );
}

pub(crate) fn audit_run(audit: &Audit<'_>, published: &Value) {
    let run_id = published["run_id"].as_str().unwrap_or_default();
    audit.emit(
        Action::ScoringRunPublished,
        Target::new(SCORING_RUN, run_id),
        json!({ "scored": published["scored"] }),
    );
}

pub(crate) async fn run_calculation(
    state: &AppState,
    caller: Caller,
) -> Result<Value, CanonicalError> {
    let by = caller.person.to_string();
    run_calculation_on(state, caller, &by, state.scoring_today()).await
}

pub(crate) async fn run_calculation_on(
    state: &AppState,
    caller: Caller,
    by: &str,
    today: chrono::NaiveDate,
) -> Result<Value, CanonicalError> {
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

    let inputs = read_run(state, &caller, today).await?;
    publish_run(state, caller.tenant, inputs, by, today).await
}

#[derive(Debug)]
struct RunInputs {
    window: crate::v3::api::scoring_nightly::ScoringWindow,
    roles: Vec<crate::v3::domain::scoring::publish::RoleInput>,
    readings: Cohort,
    rule: MainRoleRule,
    existing: Vec<PersonRole>,
    run_published: bool,
    fields: HashMap<String, String>,
}

async fn read_run(
    state: &AppState,
    caller: &Caller,
    today: chrono::NaiveDate,
) -> Result<RunInputs, CanonicalError> {
    let window =
        crate::v3::api::scoring_nightly::scoring_window(today, state.scoring_window_days());
    let roles = run_roles(state, caller.tenant).await?;
    let readings = cohort(state, caller, &roles, &window).await?;
    let rule = state
        .of(caller.tenant)
        .scoring()
        .rule()
        .await
        .map_err(|error| store_error(&error))?;
    let existing = state
        .of(caller.tenant)
        .scoring()
        .open_assignments()
        .await
        .map_err(|error| store_error(&error))?;
    let run_published = state
        .of(caller.tenant)
        .scoring()
        .has_run()
        .await
        .map_err(|error| store_error(&error))?;
    let fields = role_fields(state, caller, &readings.roster, &rule).await?;

    Ok(RunInputs {
        window,
        roles,
        readings,
        rule,
        existing,
        run_published,
        fields,
    })
}

async fn run_roles(
    state: &AppState,
    tenant: TenantId,
) -> Result<Vec<crate::v3::domain::scoring::publish::RoleInput>, CanonicalError> {
    let mut roles = state
        .of(tenant)
        .scoring()
        .list_roles()
        .await
        .map_err(|error| store_error(&error))?;
    if roles.is_empty() {
        roles = crate::v3::store::scoring_catalog::builtin_roles();
    }

    formulas_for(state, tenant, &roles).await
}

async fn publish_run(
    state: &AppState,
    tenant: TenantId,
    inputs: RunInputs,
    by: &str,
    today: chrono::NaiveDate,
) -> Result<Value, CanonicalError> {
    let id = Uuid::now_v7().to_string();
    let run_id = id.clone();
    let (planned, document) = tokio::task::spawn_blocking(move || {
        let planned = prepare(&inputs, today)?;
        let document = run_document(&planned.run, &run_id)?;
        Ok::<_, CanonicalError>((planned, document))
    })
    .await
    .map_err(|error| {
        tracing::error!(%error, "the scoring calculation did not finish");
        ScoringApiError::internal()
    })??;

    let run = crate::v3::store::scoring::NewRun {
        id: &id,
        document: &document,
        by,
    };
    state
        .of(tenant)
        .scoring()
        .publish_run(&planned.resolutions, today, run)
        .await
        .map_err(|error| store_error(&error))?;

    Ok(run_summary(&planned.run, &id))
}

fn prepare(inputs: &RunInputs, today: chrono::NaiveDate) -> Result<PlannedRun, CanonicalError> {
    let window = &inputs.window;
    crate::v3::domain::scoring::publish::prepare_run(
        &crate::v3::domain::scoring::publish::RunBuild {
            from: window_day("from", &window.from)?,
            to: window_day("to", &window.to)?,
            compare_from: window_day("compare_from", &window.compare_from)?,
            compare_to: window_day("compare_to", &window.compare_to)?,
            roster: &inputs.readings.roster,
            roster_by_role: &inputs.readings.now,
            prior_by_role: &inputs.readings.prior,
            fields: &inputs.fields,
            rule: &inputs.rule,
            roles: &inputs.roles,
            existing: &inputs.existing,
            on: today,
            run_published: inputs.run_published,
            rules: &inputs.readings.rules,
        },
    )
    .map_err(|error| ScoringApiError::invalid_field("rule", error.to_string()))
}

fn window_day(field: &str, raw: &str) -> Result<chrono::NaiveDate, CanonicalError> {
    chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .map_err(|error| ScoringApiError::invalid_field(field, error.to_string()))
}

fn run_document(prepared: &PreparedRun, id: &str) -> Result<EncodedRun, CanonicalError> {
    let mut document = serde_json::to_value(prepared).map_err(|error| run_not_encoded(&error))?;
    if let Some(object) = document.as_object_mut() {
        object.insert("run_id".to_owned(), Value::String(id.to_owned()));
    }

    EncodedRun::encode(&document).map_err(|error| run_not_encoded(&error))
}

fn run_not_encoded(error: &serde_json::Error) -> CanonicalError {
    tracing::error!(%error, "a scoring run could not be encoded");
    ScoringApiError::internal()
}

fn run_summary(prepared: &PreparedRun, id: &str) -> Value {
    let scored: u32 = prepared.reports.iter().map(|role| role.report.scored).sum();

    json!({
        "run_id": id,
        "from": prepared.from,
        "to": prepared.to,
        "roster_size": prepared.roster.len(),
        "scored": scored,
        "roles": prepared.reports.len(),
    })
}

async fn formulas_for(
    state: &AppState,
    tenant: TenantId,
    roles: &[crate::v3::store::scoring_catalog::RoleRecord],
) -> Result<Vec<crate::v3::domain::scoring::publish::RoleInput>, CanonicalError> {
    let mut loaded = Vec::with_capacity(roles.len());
    for role in roles {
        let formula = match role.formula_id {
            None => None,
            Some(formula_id) => match state
                .of(tenant)
                .scoring()
                .linked_config(role.id, formula_id)
                .await
                .map_err(|error| store_error(&error))?
            {
                Some(stored) => {
                    Some(Formula::parse(stored.document).map_err(|error| config_error(&error))?)
                }
                None if role.id == IC_ROLE_ID => Some(default_formula()),
                None if role.id == MANAGER_ROLE_ID => {
                    Some(crate::v3::domain::scoring::manager_formula())
                }
                None => None,
            },
        };
        loaded.push(crate::v3::domain::scoring::publish::RoleInput {
            id: role.id,
            name: role.name.clone(),
            formula,
        });
    }
    Ok(loaded)
}

#[derive(Debug)]
struct Cohort {
    roster: Vec<RosterPerson>,
    now: HashMap<Uuid, Vec<InputPerson>>,
    prior: HashMap<Uuid, Vec<InputPerson>>,
    rules: HashMap<Uuid, HashMap<String, NoValue>>,
}

struct FactorRead {
    values: Vec<RawValue>,
    rules: HashMap<String, NoValue>,
    absent: Vec<NoSourceRows>,
}

impl FactorRead {
    fn empty() -> Self {
        Self {
            values: Vec::new(),
            rules: HashMap::new(),
            absent: Vec::new(),
        }
    }
}

async fn cohort(
    state: &AppState,
    caller: &Caller,
    roles: &[crate::v3::domain::scoring::publish::RoleInput],
    window: &crate::v3::api::scoring_nightly::ScoringWindow,
) -> Result<Cohort, CanonicalError> {
    let formulas: Vec<(Uuid, &Formula)> = roles
        .iter()
        .filter_map(|role| role.formula.as_ref().map(|formula| (role.id, formula)))
        .collect();
    if let Some(preset) = state.preset_scores() {
        let (builtin, personal) = preset_tables(&formulas, &preset.not_applicable);
        return Ok(Cohort {
            roster: preset
                .now
                .iter()
                .map(|person| RosterPerson {
                    id: person.id.clone(),
                    name: person.name.clone(),
                })
                .collect(),
            now: each_role(&formulas, &preset.now),
            prior: each_role(&formulas, &preset.prior),
            rules: combine_rules(&formulas, &builtin, &personal)?,
        });
    }

    let bearer = service_bearer(state, caller.tenant).await?;
    let listed = state
        .identity()
        .tenant_people(&bearer)
        .await
        .map_err(|error| identity_error(&error))?;
    let people: Vec<RosterPerson> = listed
        .iter()
        .map(|(id, name)| RosterPerson {
            id: id.to_string(),
            name: name.clone(),
        })
        .collect();
    let roster = roster_of(&people);
    let ids: Vec<PersonId> = listed.iter().map(|(id, _)| *id).collect();
    if ids.is_empty() {
        return Ok(Cohort {
            roster,
            now: each_role(&formulas, &[]),
            prior: each_role(&formulas, &[]),
            rules: formulas
                .iter()
                .map(|(role, _)| (*role, HashMap::new()))
                .collect(),
        });
    }

    let now = read_cohort(
        state,
        caller,
        &formulas,
        &roster,
        &ids,
        &window.from,
        &window.to,
    )
    .await?;
    let prior = read_cohort(
        state,
        caller,
        &formulas,
        &roster,
        &ids,
        &window.compare_from,
        &window.compare_to,
    )
    .await?;
    Ok(Cohort {
        roster,
        rules: now.rules,
        now: now.now,
        prior: prior.now,
    })
}

fn each_role(
    formulas: &[(Uuid, &Formula)],
    people: &[InputPerson],
) -> HashMap<Uuid, Vec<InputPerson>> {
    formulas
        .iter()
        .map(|(role, _)| (*role, people.to_vec()))
        .collect()
}

async fn read_cohort(
    state: &AppState,
    caller: &Caller,
    formulas: &[(Uuid, &Formula)],
    roster: &[RosterPerson],
    ids: &[PersonId],
    from: &str,
    to: &str,
) -> Result<Cohort, CanonicalError> {
    let mut builtin = HashSet::new();
    let mut personal = HashSet::new();
    let mut presence = HashSet::new();
    for (_, formula) in formulas {
        let (keys, ids) = referenced_metrics(formula);
        builtin.extend(keys);
        personal.extend(ids);
        presence.extend(less_is_better_builtins(formula));
    }
    let builtin_keys: Vec<String> = builtin.into_iter().collect();
    let personal_ids: Vec<String> = personal.into_iter().collect();
    let builtin = read_builtin(
        state,
        caller.tenant,
        &FactorKeys {
            keys: &builtin_keys,
            scored: &builtin_keys.iter().cloned().collect(),
            presence: &presence,
        },
        ids,
        from,
        to,
    )
    .await?;
    let personal = read_personal(state, caller, &personal_ids, ids, from, to).await?;
    let mut values = builtin.values;
    values.extend(personal.values);
    Ok(Cohort {
        roster: roster.to_vec(),
        now: assemble_by_role(formulas, roster, &values, &builtin.absent),
        prior: HashMap::new(),
        rules: combine_rules(formulas, &builtin.rules, &personal.rules)?,
    })
}

async fn role_fields(
    state: &AppState,
    caller: &Caller,
    people: &[RosterPerson],
    rule: &MainRoleRule,
) -> Result<HashMap<String, String>, CanonicalError> {
    let Some(field) = rule.field.as_deref() else {
        return Ok(HashMap::new());
    };
    let bearer = service_bearer(state, caller.tenant).await?;
    let ids: Vec<PersonId> = people
        .iter()
        .filter_map(|person| PersonId::parse(&person.id))
        .collect();
    let values = state
        .identity()
        .profile_attribute(&bearer, &ids, field, rule.source.as_deref())
        .await
        .map_err(|error| identity_error(&error))?;
    Ok(values
        .into_iter()
        .map(|(person, value)| (person.to_string(), value))
        .collect())
}

struct ScoreView {
    document: Value,
    prepared: PreparedRun,
    has_reports: bool,
    assignments: Vec<PersonRole>,
    catalog: Vec<RoleRecord>,
    live: HashSet<Uuid>,
    visible: HashSet<PersonId>,
    viewed: Vec<(Uuid, Report)>,
}

async fn read_scores(
    Extension(state): Extension<Arc<AppState>>,
    auth: crate::v3::api::Authenticated,
    Query(query): Query<PersonQuery>,
) -> Result<Response, CanonicalError> {
    let caller = caller(&state, &auth).await?;
    let (document, prepared) = published_run(&state, caller.tenant).await?;
    let selected = optional_role(query.role.as_deref())?;

    let asked = query.person.as_deref().map(asked_person).transpose()?;

    let view = score_view(
        &state,
        caller.tenant,
        &auth,
        document,
        prepared,
        asked.as_ref(),
    )
    .await?;
    let person = shown_person(asked.as_ref(), &view)?;
    let choice = select_report(
        &view.viewed,
        &view.assignments,
        person.as_deref(),
        selected,
        &view.live,
    );

    let body = match (person, choice) {
        (_, ReportChoice::UnknownRole) => return Err(role_has_no_score()),
        (None, _) => list_json(&view, selected),
        (Some(person), ReportChoice::Found { report, .. }) => {
            detail_json(&view, Some(report), &person, selected)
        }
        (Some(person), ReportChoice::NotScored) => detail_json(&view, None, &person, selected),
    };
    Ok(Json(body).into_response())
}

async fn published_run(
    state: &AppState,
    tenant: TenantId,
) -> Result<(Value, PreparedRun), CanonicalError> {
    let stored = state
        .of(tenant)
        .scoring()
        .latest_run()
        .await
        .map_err(|error| store_error(&error))?
        .ok_or_else(|| {
            ScoringApiError::missing("scoring", "no scoring run is published".to_owned())
        })?;
    let prepared = PreparedRun::deserialize(&stored.document).map_err(|error| {
        tracing::error!(%error, "Reading the stored scoring run failed. The read stops.");
        ScoringApiError::internal()
    })?;

    Ok((stored.document, prepared))
}

async fn score_view(
    state: &AppState,
    tenant: TenantId,
    auth: &crate::v3::api::Authenticated,
    document: Value,
    prepared: PreparedRun,
    person: Option<&PersonId>,
) -> Result<ScoreView, CanonicalError> {
    let has_reports = caller_reports(state, auth, &prepared).await?;
    let (assignments, catalog) = roles_now(state, tenant, person).await?;
    let live = live_role_ids(&catalog, &prepared);

    let roster_ids: Vec<String> = prepared
        .roster
        .iter()
        .map(|person| person.id.clone())
        .collect();
    let visible = visible_people(state, auth, &roster_ids).await?;
    let shown: HashSet<String> = visible.iter().map(ToString::to_string).collect();
    let viewed = prepared
        .reports
        .iter()
        .map(|item| (item.role_id, view_for(&item.report, &shown)))
        .collect();

    Ok(ScoreView {
        document,
        prepared,
        has_reports,
        assignments,
        catalog,
        live,
        visible,
        viewed,
    })
}

async fn roles_now(
    state: &AppState,
    tenant: TenantId,
    person: Option<&PersonId>,
) -> Result<(Vec<PersonRole>, Vec<RoleRecord>), CanonicalError> {
    let view = state.of(tenant);
    let scoring = view.scoring();
    let assignments = match person {
        Some(person) => scoring.open_assignments_of(&person.to_string()).await,
        None => scoring.open_assignments().await,
    }
    .map_err(|error| store_error(&error))?;
    let catalog = state
        .of(tenant)
        .scoring()
        .list_roles()
        .await
        .map_err(|error| store_error(&error))?;

    Ok((assignments, catalog))
}

fn shown_person(
    person: Option<&PersonId>,
    view: &ScoreView,
) -> Result<Option<String>, CanonicalError> {
    let Some(person) = person else {
        return Ok(None);
    };
    require_visible(person, &view.visible, &view.prepared.roster)?;

    Ok(Some(person.to_string()))
}

fn asked_person(raw: &str) -> Result<PersonId, CanonicalError> {
    PersonId::parse(raw)
        .ok_or_else(|| ScoringApiError::invalid_field("person", "person is a person id".to_owned()))
}

fn require_visible(
    person: &PersonId,
    visible: &HashSet<PersonId>,
    roster: &[RosterPerson],
) -> Result<(), CanonicalError> {
    if visible.contains(person) {
        return Ok(());
    }

    let id = person.to_string();
    if roster.iter().any(|item| item.id == id) {
        return Err(ScoringApiError::forbidden(
            "the caller cannot see this person",
        ));
    }
    Err(ScoringApiError::missing(
        "person",
        "this person is not in the run".to_owned(),
    ))
}

fn optional_role(raw: Option<&str>) -> Result<Option<Uuid>, CanonicalError> {
    raw.map(Uuid::parse_str)
        .transpose()
        .map_err(|_| ScoringApiError::invalid_field("role", "role is a role id".to_owned()))
}

fn role_has_no_score() -> CanonicalError {
    ScoringApiError::missing("role", "that role has no score".to_owned())
}

async fn caller_reports(
    state: &AppState,
    auth: &crate::v3::api::Authenticated,
    prepared: &crate::v3::domain::scoring::publish::PreparedRun,
) -> Result<bool, CanonicalError> {
    let caller = caller(state, auth).await?;
    let bearer = auth.bearer()?;
    let ids: Vec<PersonId> = prepared
        .roster
        .iter()
        .filter_map(|person| PersonId::parse(&person.id))
        .collect();
    state
        .identity()
        .caller_has_reports(&bearer, caller.person, &ids)
        .await
        .map_err(|error| identity_error(&error))
}

struct FactorKeys<'a> {
    keys: &'a [String],
    scored: &'a HashSet<String>,
    presence: &'a HashSet<String>,
}

async fn read_builtin(
    state: &AppState,
    tenant: TenantId,
    asked: &FactorKeys<'_>,
    people: &[PersonId],
    from: &str,
    to: &str,
) -> Result<FactorRead, CanonicalError> {
    if asked.keys.is_empty() || people.is_empty() {
        return Ok(FactorRead::empty());
    }
    let Some(analytics) = state.metric_results() else {
        tracing::error!("The host gives no metric results. Scoring cannot read a built-in factor.");
        return Err(CanonicalError::internal(
            "this service has no built-in metric results, so a built-in factor cannot be read",
        )
        .create());
    };
    let mut values = Vec::new();
    let mut rules = HashMap::new();
    let mut absent = Vec::new();
    let inclusive_to = inclusive_end(to)?;
    for request in factor_requests(asked.keys, asked.presence, people, from, &inclusive_to) {
        let body = &request.body;
        let answer = builtin_results(analytics.as_ref(), tenant, body.clone()).await?;
        let rows = builtin_rows(&answer, asked.scored).map_err(|failure| uncomputed(&failure))?;
        values.extend(rows);
        absent.extend(
            no_source_rows(&answer, body, request.people)
                .map_err(|failure| uncomputed(&failure))?,
        );
        let asked = requested_keys(body);
        rules.extend(computations_of(&answer, &asked).map_err(|failure| {
            tracing::error!(
                metric_key = failure.metric_key,
                "calculation read of a built-in metric stopped the run"
            );
            unread_calculation(&failure.metric_key)
        })?);
    }
    Ok(FactorRead {
        values,
        rules,
        absent,
    })
}

async fn builtin_results(
    analytics: &dyn crate::v3::host::MetricResults,
    tenant: TenantId,
    body: Value,
) -> Result<Value, CanonicalError> {
    let read = tokio::time::timeout(
        ANALYTICS_TIMEOUT,
        analytics.metric_results(tenant.uuid(), body),
    )
    .await;
    let Ok(answered) = read else {
        tracing::error!("The built-in factor read passed its time limit. The run stops.");
        return Err(ScoringApiError::timed_out(
            "the built-in factor read passed its time limit",
        ));
    };
    answered.map_err(|error| {
        let status = error.status_code();
        if (400..500).contains(&status) {
            let detail = analytics_detail(status, error.detail());
            tracing::error!(status, detail, "Analytics refused the built-in factor read.");
            return ScoringApiError::invalid_field("config", detail);
        }
        tracing::error!(status, error = %error.detail(), "Analytics failed the built-in factor read.");
        ScoringApiError::internal()
    })
}

fn uncomputed(failure: &ViewFailure) -> CanonicalError {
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
}

fn requested_keys(body: &Value) -> Vec<String> {
    body["metrics"]
        .as_array()
        .map(|metrics| {
            metrics
                .iter()
                .filter_map(|metric| metric["metric_key"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn computations_of(
    answer: &Value,
    keys: &[String],
) -> Result<HashMap<String, NoValue>, ViewFailure> {
    let mut rules = HashMap::new();
    let Some(metrics) = answer.get("metrics").and_then(Value::as_array) else {
        let Some(key) = keys.first() else {
            return Ok(rules);
        };
        return Err(missing_calculation(key));
    };
    for metric in metrics {
        let Some(key) = metric.get("metric_key").and_then(Value::as_str) else {
            continue;
        };
        if !keys.iter().any(|asked| asked == key) {
            continue;
        }
        let Some(kind) = metric.get("computation").and_then(Value::as_str) else {
            return Err(missing_calculation(key));
        };
        let Some(rule) = no_value_from_builtin(kind) else {
            return Err(missing_calculation(key));
        };
        rules.insert(key.to_owned(), rule);
    }
    for key in keys {
        if !rules.contains_key(key) {
            return Err(missing_calculation(key));
        }
    }
    Ok(rules)
}

fn unread_calculation(metric: &str) -> CanonicalError {
    CanonicalError::internal(format!(
        "the run cannot read the calculation of metric `{metric}`"
    ))
    .create()
}

fn missing_calculation(key: &str) -> ViewFailure {
    ViewFailure {
        metric_key: key.to_owned(),
        code: "missing_calculation".to_owned(),
        message: "the calculation is missing".to_owned(),
    }
}

fn combine_rules(
    formulas: &[(Uuid, &Formula)],
    builtin: &HashMap<String, NoValue>,
    personal: &HashMap<String, NoValue>,
) -> Result<HashMap<Uuid, HashMap<String, NoValue>>, CanonicalError> {
    let mut rules = HashMap::new();
    for (role, formula) in formulas {
        let mut resolved = HashMap::new();
        for pillar in &formula.pillars {
            for metric in &pillar.metrics {
                let rule = if let Some(stated) = metric.no_value {
                    stated
                } else {
                    source_rule(metric, builtin, personal)?
                };
                resolved.insert(metric.id.clone(), rule);
            }
        }
        rules.insert(*role, resolved);
    }
    Ok(rules)
}

fn source_rule(
    metric: &crate::v3::domain::scoring::MetricEntry,
    builtin: &HashMap<String, NoValue>,
    personal: &HashMap<String, NoValue>,
) -> Result<NoValue, CanonicalError> {
    let found = match &metric.source {
        MetricSource::Builtin { metric_key } => builtin.get(metric_key).copied(),
        MetricSource::Personal { metric_id } => personal.get(metric_id).copied(),
    };
    found.ok_or_else(|| unread_calculation(&metric.label))
}

fn preset_tables(
    formulas: &[(Uuid, &Formula)],
    not_applicable: &HashSet<String>,
) -> (HashMap<String, NoValue>, HashMap<String, NoValue>) {
    let rule = |source: &str| {
        if not_applicable.contains(source) {
            NoValue::NotApplicable
        } else {
            NoValue::Zero
        }
    };
    let mut builtin = HashMap::new();
    let mut personal = HashMap::new();
    for (_, formula) in formulas {
        for pillar in &formula.pillars {
            for metric in &pillar.metrics {
                match &metric.source {
                    MetricSource::Builtin { metric_key } => {
                        builtin.insert(metric_key.clone(), rule(metric_key));
                    }
                    MetricSource::Personal { metric_id } => {
                        personal.insert(metric_id.clone(), rule(metric_id));
                    }
                }
            }
        }
    }
    (builtin, personal)
}

#[derive(Debug)]
struct FactorRequest<'a> {
    people: &'a [PersonId],
    body: Value,
}

fn factor_requests<'a>(
    keys: &[String],
    presence: &HashSet<String>,
    people: &'a [PersonId],
    from: &str,
    to: &str,
) -> Vec<FactorRequest<'a>> {
    let mut requests = Vec::new();
    for batch in people.chunks(PEOPLE_BATCH) {
        let ids: Vec<String> = batch.iter().map(ToString::to_string).collect();
        for metrics in keys.chunks(METRICS_BATCH) {
            let body = json!({
                "entity": { "type": "person", "ids": ids },
                "period": { "from": from, "to": to },
                "metrics": metrics.iter().map(|key| json!({
                    "metric_key": key,
                    "views": factor_views(presence.contains(key)),
                })).collect::<Vec<_>>(),
            });

            requests.push(FactorRequest {
                people: batch,
                body,
            });
        }
    }
    requests
}

fn factor_views(presence: bool) -> Value {
    if presence {
        json!([{ "view": "period" }, { "view": SOURCE_PRESENCE }])
    } else {
        json!([{ "view": "period" }])
    }
}

fn no_source_rows(
    answer: &Value,
    body: &Value,
    people: &[PersonId],
) -> Result<Vec<NoSourceRows>, ViewFailure> {
    let metrics = answer
        .get("metrics")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut absent = Vec::new();
    for key in presence_keys(body) {
        let views: Vec<&Value> = metrics
            .iter()
            .filter(|metric| metric["metric_key"].as_str() == Some(key))
            .filter_map(|metric| metric["views"].as_array())
            .flatten()
            .collect();
        let without_rows = people_without_rows(&views, people, key)?;

        absent.extend(without_rows.into_iter().map(|person| NoSourceRows {
            person: person.to_string(),
            key: format!("builtin:{key}"),
        }));
    }
    Ok(absent)
}

#[derive(Debug, Deserialize)]
struct PresenceRow {
    entity_id: Uuid,
    present: bool,
}

fn people_without_rows(
    views: &[&Value],
    people: &[PersonId],
    key: &str,
) -> Result<Vec<PersonId>, ViewFailure> {
    let Some(presence) = views.iter().find(|view| view["view"] == SOURCE_PRESENCE) else {
        if views.iter().any(|view| view["view"] == "not_ready") {
            return Ok(people.to_vec());
        }
        return Err(missing_presence(key));
    };
    let rows = Vec::<PresenceRow>::deserialize(&presence["values"])
        .map_err(|error| malformed_presence(key, &error))?;

    let listed: HashSet<PersonId> = rows
        .iter()
        .map(|row| PersonId::new(row.entity_id))
        .collect();
    if people.iter().any(|person| !listed.contains(person)) {
        return Err(incomplete_presence(key));
    }

    let with_rows: HashSet<PersonId> = rows
        .iter()
        .filter(|row| row.present)
        .map(|row| PersonId::new(row.entity_id))
        .collect();
    Ok(people
        .iter()
        .copied()
        .filter(|person| !with_rows.contains(person))
        .collect())
}

fn presence_keys(body: &Value) -> Vec<&str> {
    body["metrics"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|metric| {
            metric["views"]
                .as_array()
                .is_some_and(|views| views.iter().any(|view| view["view"] == SOURCE_PRESENCE))
        })
        .filter_map(|metric| metric["metric_key"].as_str())
        .collect()
}

fn missing_presence(key: &str) -> ViewFailure {
    ViewFailure {
        metric_key: key.to_owned(),
        code: "missing_source_presence".to_owned(),
        message: "the source presence view is missing".to_owned(),
    }
}

fn malformed_presence(key: &str, error: &serde_json::Error) -> ViewFailure {
    ViewFailure {
        metric_key: key.to_owned(),
        code: "malformed_source_presence".to_owned(),
        message: format!("the rows of the source presence view do not parse: {error}"),
    }
}

fn incomplete_presence(key: &str) -> ViewFailure {
    ViewFailure {
        metric_key: key.to_owned(),
        code: "incomplete_source_presence".to_owned(),
        message: "the source presence view does not list each asked person".to_owned(),
    }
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
) -> Result<FactorRead, CanonicalError> {
    if ids.is_empty() || people.is_empty() {
        return Ok(FactorRead::empty());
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
    let view = state.of(caller.tenant);
    let personal = view.personal_metrics(*caller);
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
    let mut rules = HashMap::new();
    for metric in &metrics {
        let (calculation, _) = personal.calculation(metric).await.map_err(|error| {
            tracing::error!(
                %error,
                metric_id = %metric.id,
                "calculation read of a personal metric stopped the run"
            );
            unread_calculation(&metric.id)
        })?;
        rules.insert(metric.id.clone(), personal_no_value(calculation));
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
    Ok(FactorRead {
        values,
        rules,
        absent: Vec::new(),
    })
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

async fn visible_people(
    state: &AppState,
    auth: &crate::v3::api::Authenticated,
    ids: &[String],
) -> Result<HashSet<PersonId>, CanonicalError> {
    let mut parsed = Vec::new();
    for id in ids {
        if let Some(person) = PersonId::parse(id) {
            parsed.push(person);
        }
    }
    parsed.sort_unstable();
    parsed.dedup();
    let bearer = auth.bearer()?;
    state
        .identity()
        .visible(&bearer, &parsed)
        .await
        .map_err(|error| identity_error(&error))
}

fn live_role_ids(
    catalog: &[crate::v3::store::scoring_catalog::RoleRecord],
    prepared: &crate::v3::domain::scoring::publish::PreparedRun,
) -> HashSet<Uuid> {
    if catalog.is_empty() {
        return prepared.reports.iter().map(|item| item.role_id).collect();
    }
    catalog.iter().map(|role| role.id).collect()
}

fn role_name(id: Uuid, catalog: &[crate::v3::store::scoring_catalog::RoleRecord]) -> String {
    if let Some(role) = catalog.iter().find(|role| role.id == id) {
        return role.name.clone();
    }
    if id == IC_ROLE_ID {
        return "IC".to_owned();
    }
    if id == MANAGER_ROLE_ID {
        return "Manager".to_owned();
    }
    "Role".to_owned()
}

fn role_json(id: Uuid, catalog: &[crate::v3::store::scoring_catalog::RoleRecord]) -> Value {
    json!({ "id": id, "name": role_name(id, catalog) })
}

fn roles_json(
    prepared: &crate::v3::domain::scoring::publish::PreparedRun,
    catalog: &[crate::v3::store::scoring_catalog::RoleRecord],
) -> Vec<Value> {
    let mut roles: Vec<(String, Uuid)> = if catalog.is_empty() {
        prepared
            .reports
            .iter()
            .map(|item| {
                (
                    role_name(item.role_id, catalog).to_lowercase(),
                    item.role_id,
                )
            })
            .collect()
    } else {
        let mut listed: Vec<(String, Uuid)> = catalog
            .iter()
            .map(|role| (role.name.to_lowercase(), role.id))
            .collect();
        for item in &prepared.reports {
            if listed.iter().all(|(_, id)| *id != item.role_id) {
                listed.push((
                    role_name(item.role_id, catalog).to_lowercase(),
                    item.role_id,
                ));
            }
        }
        listed
    };
    roles.sort();
    roles
        .into_iter()
        .map(|(_, id)| role_json(id, catalog))
        .collect()
}

fn list_json(view: &ScoreView, selected: Option<Uuid>) -> Value {
    let ScoreView {
        document,
        prepared,
        assignments,
        catalog,
        live,
        visible,
        viewed,
        ..
    } = view;
    let has_reports = view.has_reports;
    let header = match selected {
        Some(role) => viewed.iter().find(|(id, _)| *id == role),
        None => viewed
            .iter()
            .find(|(id, _)| *id == IC_ROLE_ID)
            .or_else(|| viewed.first()),
    };
    let Some((_, report)) = header else {
        return no_report_json(view, selected);
    };
    let ranks = report.show_ranks && has_reports;
    let people: Vec<Value> = if let Some(role) = selected {
        report
            .people
            .iter()
            .filter(|person| person_visible(&person.id, visible))
            .filter(|person| holds_role(assignments, &person.id, role, live))
            .map(|person| {
                person_row(
                    person,
                    report,
                    assignments,
                    catalog,
                    live,
                    Some(role),
                    false,
                    ranks,
                )
            })
            .collect()
    } else {
        prepared
            .roster
            .iter()
            .filter(|person| person_visible(&person.id, visible))
            .map(|person| {
                let source = main_role_id(assignments, &person.id)
                    .and_then(|role| viewed.iter().find(|(id, _)| *id == role));
                let Some((role, source)) = source else {
                    return unscored_row(
                        &person.id,
                        &person.name,
                        assignments,
                        catalog,
                        live,
                        None,
                    );
                };
                let row = source.people.iter().find(|item| item.id == person.id);
                if let Some(item) = row {
                    person_row(
                        item,
                        source,
                        assignments,
                        catalog,
                        live,
                        Some(*role),
                        true,
                        ranks,
                    )
                } else {
                    unscored_row(&person.id, &person.name, assignments, catalog, live, None)
                }
            })
            .collect()
    };
    let scored = people
        .iter()
        .filter(|person| person["scored"] == true)
        .count();
    json!({
        "run_id": document["run_id"].clone(),
        "from": document["from"],
        "to": document["to"],
        "compare_from": document["compare_from"],
        "compare_to": document["compare_to"],
        "engine_version": prepared.engine_version,
        "formula_version": report.formula_version,
        "show_ranks": ranks,
        "has_reports": has_reports,
        "scored": scored,
        "median": if selected.is_some() { shown_rank(report, report.median) } else { Value::Null },
        "roles": roles_json(prepared, catalog),
        "role": selected.map(|id| role_json(id, catalog)),
        "pillars": if selected.is_some() { serde_json::to_value(&report.pillars).unwrap_or(Value::Null) } else { json!([]) },
        "people": people,
    })
}

fn no_report_json(view: &ScoreView, selected: Option<Uuid>) -> Value {
    let document = &view.document;
    let people: Vec<Value> = selected.map_or_else(Vec::new, |role| {
        view.prepared
            .roster
            .iter()
            .filter(|person| person_visible(&person.id, &view.visible))
            .filter(|person| holds_role(&view.assignments, &person.id, role, &view.live))
            .map(|person| {
                unscored_row(
                    &person.id,
                    &person.name,
                    &view.assignments,
                    &view.catalog,
                    &view.live,
                    Some(role),
                )
            })
            .collect()
    });

    json!({
        "run_id": document["run_id"].clone(),
        "from": document["from"],
        "to": document["to"],
        "compare_from": document["compare_from"],
        "compare_to": document["compare_to"],
        "engine_version": view.prepared.engine_version,
        "formula_version": null,
        "show_ranks": false,
        "has_reports": view.has_reports,
        "scored": 0,
        "median": null,
        "roles": roles_json(&view.prepared, &view.catalog),
        "role": selected.map(|id| role_json(id, &view.catalog)),
        "pillars": [],
        "people": people,
    })
}

fn detail_json(
    view: &ScoreView,
    report: Option<&Report>,
    person: &str,
    selected: Option<Uuid>,
) -> Value {
    let ScoreView {
        document,
        prepared,
        assignments,
        catalog,
        live,
        viewed,
        ..
    } = view;
    let subject = report
        .and_then(|report| report.people.iter().find(|item| item.id == person))
        .cloned()
        .unwrap_or_else(|| unscored_person(&prepared.roster, person));
    let hidden = report.is_none()
        || crate::v3::domain::scoring::publish::suppress_scores(assignments, person, live);
    let header = report.filter(|_| !hidden);
    let show_ranks = header.is_some_and(|report| report.show_ranks) && view.has_reports;
    let body = if hidden {
        json!({
            "person_id": subject.id,
            "name": subject.name,
            "scored": false,
            "score": null,
            "band": null,
            "rank": null,
            "main_role": null,
            "is_additional": false,
            "pillars": [],
            "change": null,
            "no_data": false,
        })
    } else {
        person_body(&subject, show_ranks, assignments, catalog, live, selected)
    };
    json!({
        "run_id": document["run_id"].clone(),
        "from": document["from"],
        "to": document["to"],
        "compare_from": document["compare_from"],
        "compare_to": document["compare_to"],
        "engine_version": prepared.engine_version,
        "formula_version": header.map(|report| &report.formula_version),
        "show_ranks": show_ranks,
        "has_reports": view.has_reports,
        "winsor_low": header.map(|report| report.winsor_low),
        "winsor_high": header.map(|report| report.winsor_high),
        "scored": header.map_or(0, |report| report.scored),
        "median": shown_optional(show_ranks, serde_json::to_value(header.and_then(|report| report.median)).unwrap_or(Value::Null)),
        "bands": header.map(|report| report.bands.as_slice()).unwrap_or_default(),
        "roles": roles_json(prepared, catalog),
        "role": selected.map(|id| role_json(id, catalog)),
        "main_role": main_role_scored(assignments, person, catalog, live, viewed),
        "additional_roles": additional_json(assignments, person, catalog, live, viewed),
        "is_additional": is_additional(assignments, person, selected),
        "person": body,
    })
}

fn unscored_person(roster: &[RosterPerson], person: &str) -> PersonReport {
    let name = roster
        .iter()
        .find(|item| item.id == person)
        .map_or_else(|| person.to_owned(), |item| item.name.clone());

    PersonReport {
        id: person.to_owned(),
        name,
        scored: false,
        score: None,
        band: None,
        rank: None,
        pillars: Vec::new(),
        change: None,
        no_data: false,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "one row carries the role and the ranks"
)]
fn person_row(
    person: &PersonReport,
    report: &Report,
    assignments: &[crate::v3::domain::scoring::roles::PersonRole],
    catalog: &[crate::v3::store::scoring_catalog::RoleRecord],
    live: &HashSet<Uuid>,
    role: Option<Uuid>,
    all_view: bool,
    ranks: bool,
) -> Value {
    if crate::v3::domain::scoring::publish::suppress_scores(assignments, &person.id, live) {
        return unscored_row(&person.id, &person.name, assignments, catalog, live, None);
    }
    let pillars = if all_view {
        json!([])
    } else {
        serde_json::to_value(
            person
                .pillars
                .iter()
                .map(|pillar| {
                    json!({
                        "id": pillar.id,
                        "name": pillar.name,
                        "points": pillar.points,
                        "level": pillar.level,
                        "band": pillar.band,
                        "applicable": pillar.applicable,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .unwrap_or(json!([]))
    };
    json!({
        "person_id": person.id,
        "name": person.name,
        "scored": person.scored,
        "score": person.score,
        "band": person.band,
        "rank": if ranks { shown_rank(report, person.rank) } else { Value::Null },
        "delta": person.change.as_ref().map(|change| change.total),
        "main_role": main_role_json(assignments, &person.id, catalog, live),
        "is_additional": is_additional(assignments, &person.id, role.filter(|_| !all_view)),
        "pillars": pillars,
        "no_data": person.no_data,
    })
}

fn unscored_row(
    id: &str,
    name: &str,
    assignments: &[crate::v3::domain::scoring::roles::PersonRole],
    catalog: &[crate::v3::store::scoring_catalog::RoleRecord],
    live: &HashSet<Uuid>,
    role: Option<Uuid>,
) -> Value {
    json!({
        "person_id": id,
        "name": name,
        "scored": false,
        "score": null,
        "band": null,
        "rank": null,
        "delta": null,
        "main_role": main_role_json(assignments, id, catalog, live),
        "is_additional": is_additional(assignments, id, role),
        "pillars": [],
        "no_data": false,
    })
}

fn holds_role(
    assignments: &[crate::v3::domain::scoring::roles::PersonRole],
    person: &str,
    role: Uuid,
    live: &HashSet<Uuid>,
) -> bool {
    if crate::v3::domain::scoring::publish::suppress_scores(assignments, person, live) {
        return false;
    }
    assignments.iter().any(|row| {
        row.person_id == person
            && row.valid_to.is_none()
            && row.role_id == Some(role)
            && live.contains(&role)
    })
}

fn is_additional(
    assignments: &[crate::v3::domain::scoring::roles::PersonRole],
    person: &str,
    selected: Option<Uuid>,
) -> bool {
    let Some(role) = selected else {
        return false;
    };
    main_role_id(assignments, person) != Some(role)
}

fn main_role_scored(
    assignments: &[crate::v3::domain::scoring::roles::PersonRole],
    person: &str,
    catalog: &[crate::v3::store::scoring_catalog::RoleRecord],
    live: &HashSet<Uuid>,
    viewed: &[(Uuid, Report)],
) -> Value {
    let Some(role) = main_role_id(assignments, person).filter(|role| live.contains(role)) else {
        return Value::Null;
    };
    let found = viewed
        .iter()
        .find(|(id, _)| *id == role)
        .and_then(|(_, report)| report.people.iter().find(|item| item.id == person));
    json!({
        "id": role,
        "name": role_name(role, catalog),
        "score": found.and_then(|item| item.score),
        "band": found.and_then(|item| item.band.clone()),
        "no_data": found.is_some_and(|item| item.no_data),
    })
}

fn main_role_json(
    assignments: &[crate::v3::domain::scoring::roles::PersonRole],
    person: &str,
    catalog: &[crate::v3::store::scoring_catalog::RoleRecord],
    live: &HashSet<Uuid>,
) -> Value {
    let Some(role) = main_role_id(assignments, person).filter(|role| live.contains(role)) else {
        return Value::Null;
    };
    role_json(role, catalog)
}

fn additional_json(
    assignments: &[crate::v3::domain::scoring::roles::PersonRole],
    person: &str,
    catalog: &[crate::v3::store::scoring_catalog::RoleRecord],
    live: &HashSet<Uuid>,
    viewed: &[(Uuid, Report)],
) -> Vec<Value> {
    let mut roles: Vec<Uuid> = assignments
        .iter()
        .filter(|row| {
            row.person_id == person
                && row.valid_to.is_none()
                && row.kind == crate::v3::domain::scoring::roles::RoleKind::Additional
                && row.role_id.is_some_and(|role| live.contains(&role))
        })
        .filter_map(|row| row.role_id)
        .collect();
    roles.sort_by_key(|role| role_name(*role, catalog).to_lowercase());
    let hidden = crate::v3::domain::scoring::publish::suppress_scores(assignments, person, live);

    roles
        .into_iter()
        .map(|role| {
            let scored = viewed
                .iter()
                .find(|(id, _)| *id == role)
                .and_then(|(_, report)| report.people.iter().find(|item| item.id == person))
                .filter(|_| !hidden);
            json!({
                "id": role,
                "name": role_name(role, catalog),
                "score": scored.and_then(|item| item.score),
                "band": scored.and_then(|item| item.band.clone()),
                "no_data": scored.is_some_and(|item| item.no_data),
            })
        })
        .collect()
}

fn person_body(
    person: &PersonReport,
    show_ranks: bool,
    assignments: &[crate::v3::domain::scoring::roles::PersonRole],
    catalog: &[crate::v3::store::scoring_catalog::RoleRecord],
    live: &HashSet<Uuid>,
    selected: Option<Uuid>,
) -> Value {
    json!({
        "person_id": person.id,
        "name": person.name,
        "scored": person.scored,
        "score": person.score,
        "band": person.band,
        "rank": show_ranks.then_some(person.rank).flatten(),
        "main_role": main_role_json(assignments, &person.id, catalog, live),
        "is_additional": is_additional(assignments, &person.id, selected),
        "no_data": person.no_data,
        "pillars": person.pillars.iter().map(|pillar| json!({
            "id": pillar.id,
            "name": pillar.name,
            "weight": pillar.weight,
            "points": pillar.points,
            "level": pillar.level,
            "band": pillar.band,
            "applicable": pillar.applicable,
            "share": pillar.share,
            "metrics": pillar.metrics.iter().map(|metric| json!({
                "metric_id": metric.id,
                "label": metric.label,
                "unit": metric.unit,
                "raw": metric.raw,
                "percentile": metric.applicable.then_some(metric.percentile),
                "median": metric.median,
                "weight": metric.weight,
                "better": metric.better,
                "source": metric.source,
                "no_value": metric.no_value,
                "applicable": metric.applicable,
                "share": metric.share,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "change": person.change,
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

fn analytics_detail(status: u16, detail: &str) -> String {
    let message: String = detail.chars().take(180).collect();
    if message.is_empty() {
        format!("analytics refused a built-in factor ({status})")
    } else {
        format!("analytics refused a built-in factor ({status}): {message}")
    }
}

async fn service_bearer(state: &AppState, tenant: TenantId) -> Result<Bearer, CanonicalError> {
    #[cfg(test)]
    if let Some(token) = state.test_bearer() {
        return Ok(Bearer::synthetic(token));
    }
    let Some(service) = state.scoring_service() else {
        tracing::error!("scoring has no service credential, so it cannot read the tenant");
        return Err(CanonicalError::internal(
            "scoring has no service credential, so it cannot read the tenant",
        )
        .create());
    };
    service.bearer(tenant).await.map_err(|error| {
        tracing::error!(%tenant, %error, "the scoring service token was not issued");
        ScoringApiError::internal()
    })
}

async fn caller(
    state: &AppState,
    auth: &crate::v3::api::Authenticated,
) -> Result<Caller, CanonicalError> {
    super::caller(state, auth, || {
        ScoringApiError::forbidden("the caller could not be identified")
    })
    .await
}

async fn admin(
    state: &AppState,
    auth: &crate::v3::api::Authenticated,
) -> Result<Caller, CanonicalError> {
    super::require_admin(state, auth, || {
        ScoringApiError::forbidden("admin role required for this operation")
    })
    .await
}

fn asked_role(role: Option<&str>) -> Result<Uuid, CanonicalError> {
    let Some(role) = role else {
        return Ok(IC_ROLE_ID);
    };
    Uuid::parse_str(role)
        .map_err(|_| ScoringApiError::invalid_field("role", "role is a role id".to_owned()))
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
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    use std::sync::Arc;

    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use serde_json::Value;
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::register_routes;
    use crate::v3::api::AppState;
    use crate::v3::chat::ChatClient;
    use crate::v3::domain::access::{Caller, PersonId};
    use crate::v3::domain::query::metric_query::{People, Warehouse};
    use crate::v3::domain::scoring::roles::{PersonRole, RoleKind, RoleSource};
    use crate::v3::domain::scoring::{Formula, InputPerson, PresetReadings};
    use crate::v3::store::catalog::Catalog;
    use crate::v3::store::definitions::memory::MemoryDefinitions;
    use crate::v3::store::identity::IdentityClient;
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
            values: factors,
            no_source_rows: BTreeSet::new(),
        }
    }

    fn state() -> AppState {
        let manager = Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil());
        let stranger = Uuid::parse_str(STRANGER).unwrap_or(Uuid::nil());
        AppState::new(
            Warehouse::for_tests(
                insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                    "http://clickhouse.invalid",
                    "insight",
                )),
                People::new("identity"),
            ),
            Arc::new(MemoryDefinitions::new()),
            ChatClient::keyless(),
            IdentityClient::admin(manager)
                .with_strangers(&[stranger])
                .with_reports(true),
            crate::v3::api::Datasets::offline("http://offline.invalid"),
            Catalog::fixed(Vec::new()),
        )
        .with_preset_scores(PresetReadings {
            not_applicable: rates(),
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

    fn assert_every_metric_median(detail: &Value, expected: f64) {
        let empty = Vec::new();
        let medians: Vec<Option<f64>> = detail["person"]["pillars"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .flat_map(|pillar| pillar["metrics"].as_array().unwrap_or(&empty))
            .map(|metric| metric["median"].as_f64())
            .collect();

        assert!(!medians.is_empty(), "{detail}");
        assert!(
            medians.iter().all(|median| *median == Some(expected)),
            "every metric median is {expected}: {medians:?}"
        );
    }

    #[tokio::test]
    async fn the_list_keeps_only_people_identity_marks_visible() {
        let readings = || {
            vec![
                on_every_metric(MANAGER, 2.0),
                on_every_metric(REPORT, 3.0),
                on_every_metric(INDIRECT, 4.0),
                on_every_metric(STRANGER, 1.0),
            ]
        };
        let state = state().with_preset_scores(PresetReadings {
            not_applicable: rates(),
            now: readings(),
            prior: readings(),
        });
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state),
        );
        let config = sample(2, 100);
        let (status, _) = send(app.clone(), "PUT", "/v1/scoring/config", Some(config)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, created) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(serde_json::json!({})),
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
        let scores: std::collections::HashSet<i64> = list["people"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .filter_map(|person| person["score"].as_i64())
            .collect();
        assert_eq!(scores.len(), 3, "no two people tie: {list}");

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
        assert_every_metric_median(&detail, 2.5);
        assert_eq!(
            detail["scored"], 4,
            "the profile counts the whole role: {detail}"
        );
        assert_eq!(detail["person"]["rank"], 2, "{detail}");
        assert!(
            detail["person"]["change"]["from_peers"].is_null(),
            "{detail}"
        );
        assert!(
            detail["person"]["change"]["from_this_person"].is_null(),
            "{detail}"
        );

        let (shown, best) = send(
            app.clone(),
            "GET",
            &format!("/v1/scoring?person={INDIRECT}"),
            None,
        )
        .await;
        assert_eq!(shown, StatusCode::OK, "{best}");
        assert_eq!(best["person"]["rank"], 1);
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
        config["version"] = Value::from(version);
        config
    }

    fn window(extra: Value) -> Value {
        let mut body = serde_json::json!({});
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
            current_config(app.clone()).await["config"]["version"],
            "2.2"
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
        assert_eq!(read["config"]["version"], "2.2", "{read}");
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
            Some(window(serde_json::json!({}))),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{run}");
        assert!(run["run_id"].is_string(), "{run}");
        let read = current_config(app.clone()).await;
        assert_eq!(read["version"], 1, "{read}");
        assert_eq!(read["config"]["version"], "2.2", "{read}");
        assert_eq!(
            read["config"]["pillars"][0]["id"], "00000000-0000-4000-8000-0000000000d1",
            "{read}"
        );

        let (status, list) = send(app.clone(), "GET", "/v1/scoring", None).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["formula_version"], "2.2", "{list}");
        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(detail["formula_version"], "2.2", "{detail}");
        assert_eq!(detail["winsor_low"], 5, "{detail}");
        assert_eq!(detail["winsor_high"], 95, "{detail}");
        let metric = &detail["person"]["pillars"][0]["metrics"][0];
        assert_eq!(metric["weight"], 34, "{detail}");
        assert_eq!(metric["better"], "more", "{detail}");
        assert_eq!(
            metric["source"],
            serde_json::json!({"kind": "builtin", "metric_key": "tasks.closed_task"}),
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

        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(
            detail["person"]["pillars"][0]["metrics"][0]["source"],
            serde_json::json!({"kind": "builtin", "metric_key": "tasks.closed_task"}),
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

        assert_eq!(status, StatusCode::BAD_REQUEST, "{run}");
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

        assert_eq!(status, StatusCode::BAD_REQUEST, "{preview}");
        let read = current_config(app).await;
        assert_eq!(read["version"], 1, "{read}");
        assert_eq!(read["config"]["version"], "2.2", "{read}");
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
                serde_json::json!({"config_version": 1, "scoring_version": "2.1"}),
            )),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{run}");
        let read = current_config(app.clone()).await;
        assert_eq!(read["version"], 2, "{read}");
        assert_eq!(read["config"]["version"], "1.5", "{read}");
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

    fn sample(_min_peers: u32, winsor_high: u8) -> Value {
        let Ok(mut body) = serde_json::to_value(crate::v3::domain::scoring::default_formula())
        else {
            panic!("the default formula encodes");
        };
        if winsor_high > 100 {
            body["winsor_high"] = serde_json::json!(winsor_high);
        }
        body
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
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

        let mut personal = sample(2, 100);
        personal["pillars"][0]["metrics"][0]["source"] = serde_json::json!({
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
        assert_eq!(status, StatusCode::BAD_REQUEST, "{preview}");
        let (status, missing) = send(app, "GET", "/v1/scoring", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    }

    #[tokio::test]
    async fn a_run_of_one_tenant_stores_its_run_in_that_tenant_only() {
        use crate::v3::domain::access::TenantId;

        let state = state();
        let person = PersonId::new(Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil()));
        let other = TenantId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00b2))
            .unwrap_or_else(|| panic!("the tenant is not nil"));

        let of_b = super::run_calculation(&state, Caller::administrator(person, other)).await;

        assert!(of_b.is_ok(), "{of_b:?}");
        assert!(
            super::published_run(&state, other).await.is_ok(),
            "B's run is stored in B"
        );
        assert!(
            super::published_run(&state, TenantId::TEST).await.is_err(),
            "A has no run until A is scored"
        );

        let of_a = super::run_calculation(&state, Caller::admin(person)).await;

        assert!(of_a.is_ok(), "{of_a:?}");
        let run_id = |run: &Result<Value, toolkit_canonical_errors::CanonicalError>| {
            run.as_ref()
                .map_or(Value::Null, |run| run["run_id"].clone())
        };
        assert_ne!(run_id(&of_a), run_id(&of_b), "each tenant has its own run");
        let (b_document, _) = super::published_run(&state, other)
            .await
            .unwrap_or_else(|error| panic!("B's run stays: {error:?}"));
        assert_eq!(
            b_document["run_id"],
            run_id(&of_b),
            "A's run leaves B's run as it was"
        );
    }

    #[tokio::test]
    async fn saving_a_formula_for_a_role_without_one_makes_the_run_score_it() {
        let state = state();
        let role = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .create_role("Designer")
            .await
            .unwrap_or_else(|error| panic!("the role is created: {error}"));
        let formula_id = Uuid::now_v7();
        let mut document = serde_json::to_value(crate::v3::domain::scoring::manager_formula())
            .unwrap_or(Value::Null);
        document["id"] = Value::from(formula_id.to_string());
        let formula: Formula = serde_json::from_value(document)
            .unwrap_or_else(|error| panic!("the formula decodes: {error}"));
        let caller = Caller::admin(PersonId::new(
            Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil()),
        ));

        super::store_config(&state, &caller, role.id, formula, None)
            .await
            .unwrap_or_else(|error| panic!("the config is saved: {error}"));

        let roles = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .list_roles()
            .await
            .unwrap_or_else(|error| panic!("the roles list: {error}"));
        let loaded = super::formulas_for(&state, crate::v3::domain::access::TenantId::TEST, &roles)
            .await
            .unwrap_or_else(|error| panic!("the formulas load: {error}"));
        let designer = loaded
            .iter()
            .find(|input| input.id == role.id)
            .unwrap_or_else(|| panic!("the role is loaded"));
        assert!(designer.formula.is_some());
        let linked = roles.iter().find(|record| record.id == role.id);
        assert_eq!(
            linked.and_then(|record| record.formula_id),
            Some(formula_id)
        );
    }

    fn formula_with_id(id: Uuid) -> Formula {
        let mut document = serde_json::to_value(crate::v3::domain::scoring::manager_formula())
            .unwrap_or(Value::Null);
        document["id"] = Value::from(id.to_string());

        serde_json::from_value(document)
            .unwrap_or_else(|error| panic!("the formula decodes: {error}"))
    }

    #[tokio::test]
    async fn a_run_scores_a_role_with_the_formula_the_role_links() {
        use crate::v3::store::scoring_catalog::FormulaLink;

        let state = state();
        let role = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .create_role("Designer")
            .await
            .unwrap_or_else(|error| panic!("the role is created: {error}"));
        let caller = Caller::admin(PersonId::new(
            Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil()),
        ));
        let earlier = Uuid::now_v7();
        let later = Uuid::now_v7();
        for id in [earlier, later] {
            super::store_config(&state, &caller, role.id, formula_with_id(id), None)
                .await
                .unwrap_or_else(|error| panic!("the config is saved: {error}"));
        }

        let relinked = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .update_role(role.id, None, FormulaLink::Set(Some(earlier)))
            .await;

        assert!(relinked.is_ok(), "{relinked:?}");
        let roles = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .list_roles()
            .await
            .unwrap_or_else(|error| panic!("the roles list: {error}"));
        let loaded = super::formulas_for(&state, crate::v3::domain::access::TenantId::TEST, &roles)
            .await
            .unwrap_or_else(|error| panic!("the formulas load: {error}"));
        let used = loaded
            .iter()
            .find(|input| input.id == role.id)
            .and_then(|input| input.formula.as_ref())
            .map(|formula| formula.id.clone());
        assert_eq!(used, Some(earlier.to_string()));
    }

    async fn a_formula_id_in_another_spelling_links_the_saved_formula(state: AppState) {
        let caller = Caller::admin(PersonId::new(
            Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil()),
        ));

        for spell in [
            |id: Uuid| id.hyphenated().to_string().to_uppercase(),
            |id: Uuid| id.simple().to_string(),
        ] {
            let role = state
                .of(crate::v3::domain::access::TenantId::TEST)
                .scoring()
                .create_role(&crate::v3::live_mariadb::unique("Role"))
                .await
                .unwrap_or_else(|error| panic!("the role is created: {error}"));
            let formula_id = Uuid::now_v7();
            let spelled = spell(formula_id);
            let mut document = serde_json::to_value(crate::v3::domain::scoring::manager_formula())
                .unwrap_or(Value::Null);
            document["id"] = Value::from(spelled.clone());
            let formula: Formula = serde_json::from_value(document)
                .unwrap_or_else(|error| panic!("the formula decodes: {error}"));

            super::store_config(&state, &caller, role.id, formula, None)
                .await
                .unwrap_or_else(|error| panic!("the config is saved: {error}"));

            let roles = state
                .of(crate::v3::domain::access::TenantId::TEST)
                .scoring()
                .list_roles()
                .await
                .unwrap_or_else(|error| panic!("the roles list: {error}"));
            let loaded =
                super::formulas_for(&state, crate::v3::domain::access::TenantId::TEST, &roles)
                    .await
                    .unwrap_or_else(|error| panic!("the formulas load: {error}"));
            let used = loaded
                .iter()
                .find(|input| input.id == role.id)
                .and_then(|input| input.formula.as_ref())
                .map(|formula| formula.id.clone());
            assert_eq!(used, Some(formula_id.to_string()), "saved as {spelled}");
        }
    }

    #[tokio::test]
    async fn a_formula_id_in_another_spelling_links_the_saved_formula_in_memory() {
        a_formula_id_in_another_spelling_links_the_saved_formula(state()).await;
    }

    #[tokio::test]
    async fn saving_a_built_in_formula_keeps_the_role_scored() {
        use crate::v3::domain::scoring::MANAGER_ROLE_ID;

        let state = state();
        let formula_id = Uuid::now_v7();
        let mut document = serde_json::to_value(crate::v3::domain::scoring::manager_formula())
            .unwrap_or(Value::Null);
        document["id"] = Value::from(formula_id.to_string());
        let formula: Formula = serde_json::from_value(document)
            .unwrap_or_else(|error| panic!("the formula decodes: {error}"));
        let caller = Caller::admin(PersonId::new(
            Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil()),
        ));

        super::store_config(&state, &caller, MANAGER_ROLE_ID, formula, None)
            .await
            .unwrap_or_else(|error| panic!("the config is saved: {error}"));

        let roles = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .list_roles()
            .await
            .unwrap_or_else(|error| panic!("the roles list: {error}"));
        let loaded = super::formulas_for(&state, crate::v3::domain::access::TenantId::TEST, &roles)
            .await
            .unwrap_or_else(|error| panic!("the formulas load: {error}"));
        let used = loaded
            .iter()
            .find(|input| input.id == MANAGER_ROLE_ID)
            .and_then(|input| input.formula.as_ref())
            .map(|formula| formula.id.clone());
        assert_eq!(used, Some(formula_id.to_string()));
    }

    async fn a_designer_who_is_also_an_analyst(state: AppState) -> (axum::Router, Uuid, Uuid) {
        a_designer_who_is_also_an_analyst_on(&Arc::new(state)).await
    }

    async fn a_designer_who_is_also_an_analyst_on(
        state: &Arc<AppState>,
    ) -> (axum::Router, Uuid, Uuid) {
        use crate::v3::domain::scoring::roles::{PersonRole, RoleKind, RoleSource};

        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), state);
        let formula_id = Uuid::now_v7();
        let analyst = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .create_role("Analyst")
            .await
            .unwrap_or_else(|error| panic!("the role is created: {error}"));
        let designer = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .create_role("Designer")
            .await
            .unwrap_or_else(|error| panic!("the role is created: {error}"));

        let mut formula = serde_json::to_value(crate::v3::domain::scoring::manager_formula())
            .unwrap_or(Value::Null);
        formula["id"] = Value::from(formula_id.to_string());
        let (status, saved) = send(
            app.clone(),
            "PUT",
            &format!("/v1/scoring/config?role={}", analyst.id),
            Some(formula),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");

        let rows = [
            (designer.id, RoleKind::Main),
            (analyst.id, RoleKind::Additional),
        ]
        .into_iter()
        .map(|(role, kind)| PersonRole {
            id: Uuid::now_v7(),
            person_id: REPORT.to_owned(),
            role_id: Some(role),
            kind,
            source: RoleSource::Admin,
            valid_from: None,
            valid_to: None,
        })
        .collect();
        let placed = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .save_assignments(rows)
            .await;
        assert!(placed.is_ok(), "{placed:?}");

        let (status, run) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{run}");

        (app, analyst.id, designer.id)
    }

    #[tokio::test]
    async fn a_main_role_without_a_formula_shows_no_score_of_another_role() {
        let (app, analyst, _) = a_designer_who_is_also_an_analyst(state()).await;

        let (status, main) = send(
            app.clone(),
            "GET",
            &format!("/v1/scoring?person={REPORT}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{main}");
        assert_eq!(main["person"]["scored"], false, "{main}");
        assert!(main["person"]["score"].is_null(), "{main}");
        assert!(main["formula_version"].is_null(), "{main}");
        assert_eq!(main["bands"], serde_json::json!([]), "{main}");

        let (status, additional) = send(
            app,
            "GET",
            &format!("/v1/scoring?person={REPORT}&role={analyst}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{additional}");
        assert_eq!(additional["person"]["scored"], true, "{additional}");
        assert!(additional["person"]["score"].is_i64(), "{additional}");
    }

    async fn also_assigned(state: &AppState, rows: &[(&str, Uuid, RoleKind)]) {
        let mut assignments = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .open_assignments()
            .await
            .unwrap_or_else(|error| panic!("the assignments are read: {error}"));
        assignments.extend(rows.iter().map(|(person, role, kind)| PersonRole {
            id: Uuid::now_v7(),
            person_id: (*person).to_owned(),
            role_id: Some(*role),
            kind: *kind,
            source: RoleSource::Admin,
            valid_from: None,
            valid_to: None,
        }));
        let placed = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .save_assignments(assignments)
            .await;
        assert!(placed.is_ok(), "{placed:?}");
    }

    #[tokio::test]
    async fn a_role_without_a_formula_lists_its_visible_holders_as_not_scored() {
        let state = Arc::new(state());
        let (app, _, designer) = a_designer_who_is_also_an_analyst_on(&state).await;
        also_assigned(
            &state,
            &[
                (INDIRECT, designer, RoleKind::Additional),
                (STRANGER, designer, RoleKind::Main),
            ],
        )
        .await;

        let (status, list) = send(app, "GET", &format!("/v1/scoring?role={designer}"), None).await;

        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["role"]["id"], designer.to_string(), "{list}");
        assert_eq!(list["scored"], 0, "{list}");
        assert!(list["formula_version"].is_null(), "{list}");
        assert_eq!(list["pillars"], serde_json::json!([]), "{list}");
        let people = list["people"].as_array().cloned().unwrap_or_default();
        let ids: Vec<&str> = people
            .iter()
            .filter_map(|person| person["person_id"].as_str())
            .collect();
        assert_eq!(ids.len(), 2, "{list}");
        assert!(ids.contains(&REPORT), "{list}");
        assert!(ids.contains(&INDIRECT), "{list}");
        for person in &people {
            assert_eq!(person["scored"], false, "{list}");
            assert!(person["score"].is_null(), "{list}");
            assert!(person["band"].is_null(), "{list}");
            assert!(person["rank"].is_null(), "{list}");
        }
        let holder = |id: &str| {
            people
                .iter()
                .find(|person| person["person_id"] == id)
                .cloned()
                .unwrap_or(Value::Null)
        };
        assert_eq!(
            holder(REPORT)["main_role"]["id"],
            designer.to_string(),
            "{list}"
        );
        assert_eq!(holder(REPORT)["is_additional"], false, "{list}");
        assert_ne!(
            holder(INDIRECT)["main_role"]["id"],
            designer.to_string(),
            "{list}"
        );
        assert_eq!(holder(INDIRECT)["is_additional"], true, "{list}");
    }

    #[tokio::test]
    async fn a_role_without_a_formula_that_nobody_holds_lists_nobody() {
        let state = Arc::new(state());
        let (app, _, _) = a_designer_who_is_also_an_analyst_on(&state).await;
        let reviewer = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .create_role("Reviewer")
            .await
            .unwrap_or_else(|error| panic!("the role is created: {error}"));

        let (status, list) = send(
            app,
            "GET",
            &format!("/v1/scoring?role={}", reviewer.id),
            None,
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["people"], serde_json::json!([]), "{list}");
        assert_eq!(list["role"]["id"], reviewer.id.to_string(), "{list}");
    }

    #[tokio::test]
    async fn a_role_without_a_formula_keeps_the_roles() {
        let (app, analyst, designer) = a_designer_who_is_also_an_analyst(state()).await;

        let (status, list) = send(
            app.clone(),
            "GET",
            &format!("/v1/scoring?role={designer}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["role"]["id"], designer.to_string(), "{list}");
        let roles: Vec<&str> = list["roles"]
            .as_array()
            .map(|roles| {
                roles
                    .iter()
                    .filter_map(|role| role["id"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert!(roles.contains(&designer.to_string().as_str()), "{list}");
        assert!(roles.contains(&analyst.to_string().as_str()), "{list}");

        let (status, profile) = send(
            app.clone(),
            "GET",
            &format!("/v1/scoring?person={REPORT}&role={designer}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{profile}");
        assert_eq!(profile["person"]["scored"], false, "{profile}");

        let (status, unknown) = send(
            app,
            "GET",
            &format!("/v1/scoring?role={}", Uuid::now_v7()),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}");
        assert_eq!(unknown["context"]["resource_name"], "role", "{unknown}");
    }

    async fn an_analyst_whose_main_role_is_gone() -> (axum::Router, Uuid) {
        let state = Arc::new(state());
        let (app, analyst, designer) = a_designer_who_is_also_an_analyst_on(&state).await;
        let deleted = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .delete_role(designer, day("2026-12-03"))
            .await;
        assert!(deleted.is_ok(), "{deleted:?}");

        (app, analyst)
    }

    #[tokio::test]
    async fn an_additional_role_has_no_score_once_the_main_role_is_gone() {
        let (app, analyst) = an_analyst_whose_main_role_is_gone().await;

        let (status, profile) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;

        assert_eq!(status, StatusCode::OK, "{profile}");
        let additional = &profile["additional_roles"][0];
        assert_eq!(additional["id"], analyst.to_string(), "{profile}");
        assert!(additional["score"].is_null(), "{profile}");
        assert!(additional["band"].is_null(), "{profile}");
    }

    #[tokio::test]
    async fn a_hidden_profile_has_no_formula_version_bands_or_median() {
        let (app, analyst) = an_analyst_whose_main_role_is_gone().await;

        let (status, profile) = send(
            app,
            "GET",
            &format!("/v1/scoring?person={REPORT}&role={analyst}"),
            None,
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{profile}");
        assert_eq!(profile["person"]["scored"], false, "{profile}");
        assert!(profile["formula_version"].is_null(), "{profile}");
        assert_eq!(profile["bands"], serde_json::json!([]), "{profile}");
        assert!(profile["median"].is_null(), "{profile}");
    }

    #[tokio::test]
    async fn a_role_read_with_no_published_run_names_the_scoring_resource() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );

        let (status, missing) = send(
            app,
            "GET",
            &format!("/v1/scoring?role={}", Uuid::now_v7()),
            None,
        )
        .await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
        assert_eq!(missing["context"]["resource_name"], "scoring", "{missing}");
    }

    #[tokio::test]
    async fn a_run_with_no_reports_lists_nobody() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let created = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .create_role("Designer")
            .await;
        assert!(created.is_ok(), "{created:?}");
        for built_in in crate::v3::store::scoring_catalog::builtin_roles() {
            let deleted = state
                .of(crate::v3::domain::access::TenantId::TEST)
                .scoring()
                .delete_role(built_in.id, day("2026-12-01"))
                .await;
            assert!(deleted.is_ok(), "{deleted:?}");
        }
        let (status, run) = send(
            app.clone(),
            "POST",
            "/v1/scoring/runs",
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["roles"], 0, "{run}");

        let (status, list) = send(app, "GET", "/v1/scoring", None).await;

        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["run_id"], run["run_id"], "{list}");
        assert_eq!(list["people"], serde_json::json!([]), "{list}");
    }
    fn day(raw: &str) -> chrono::NaiveDate {
        chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
            .unwrap_or_else(|error| panic!("{raw}: {error}"))
    }

    fn on_every_metric(id: &str, value: f64) -> InputPerson {
        let values = crate::v3::domain::scoring::default_formula()
            .pillars
            .iter()
            .flat_map(|pillar| pillar.metrics.iter())
            .map(|metric| (metric.id.clone(), value))
            .collect();

        InputPerson {
            id: id.to_owned(),
            name: id.to_owned(),
            values,
            no_source_rows: BTreeSet::new(),
        }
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
            values: factors,
            no_source_rows: BTreeSet::new(),
        }
    }

    async fn latest_run(state: &AppState) -> crate::v3::store::scoring::StoredRun {
        state
            .of(crate::v3::domain::access::TenantId::TEST)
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
            not_applicable: rates(),
            now: readings(2.0),
            prior: readings(1.0),
        }));
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;
        assert!(ran.is_ok(), "{ran:?}");
        let old = latest_run(&state).await.document;
        assert!(!label.is_empty());
        let old = crate::v3::store::scoring::EncodedRun::encode(&old)
            .unwrap_or_else(|error| panic!("{error}"));
        let inserted = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .insert_run("old-run", &old, MANAGER)
            .await;
        assert!(inserted.is_ok(), "{inserted:?}");

        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        detail["person"]["pillars"][0]["metrics"][0]["source"].clone()
    }

    #[tokio::test]
    async fn the_nightly_run_of_one_tenant_publishes_nothing_for_another() {
        let tenant_b = crate::v3::domain::access::TenantId::new(Uuid::from_u128(0xb))
            .unwrap_or_else(|| panic!("not nil"));
        let readings = vec![engineer(MANAGER, 2.0), engineer(REPORT, 3.0)];
        let state = state().with_preset_scores(PresetReadings {
            not_applicable: rates(),
            now: readings.clone(),
            prior: readings,
        });
        let has_run = |tenant| {
            let state = &state;
            async move {
                state
                    .of(tenant)
                    .scoring()
                    .has_run()
                    .await
                    .unwrap_or_else(|error| panic!("{error}"))
            }
        };

        let ran =
            crate::v3::api::scoring_nightly::run_nightly(&state, tenant_b, day("2026-12-03")).await;

        assert!(ran.is_ok(), "{ran:?}");
        assert!(has_run(tenant_b).await, "B's run is stored in B");
        assert!(
            !has_run(crate::v3::domain::access::TenantId::TEST).await,
            "A has no run until A is scored"
        );
    }

    #[tokio::test]
    async fn the_nightly_run_is_audited_once_as_the_service_in_its_tenant() {
        let tenant_b = crate::v3::domain::access::TenantId::new(Uuid::from_u128(0xb))
            .unwrap_or_else(|| panic!("not nil"));
        let readings = vec![engineer(MANAGER, 2.0), engineer(REPORT, 3.0)];
        let (emitter, mut records) =
            insight_audit::Emitter::recording(super::super::audit::SERVICE);
        let state = state()
            .with_preset_scores(PresetReadings {
                not_applicable: rates(),
                now: readings.clone(),
                prior: readings,
            })
            .with_audit(emitter);

        let ran =
            crate::v3::api::scoring_nightly::run_nightly(&state, tenant_b, day("2026-12-03")).await;

        let published = ran.unwrap_or_else(|error| panic!("{error:?}"));
        let mut seen = Vec::new();
        while let Ok(record) = records.try_recv() {
            seen.push(
                record
                    .envelope()
                    .unwrap_or_else(|error| panic!("a record holds an envelope: {error}")),
            );
        }
        assert_eq!(seen.len(), 1, "one run is one event: {seen:?}");
        let event = &seen[0];
        assert_eq!(event.action, insight_audit::Action::ScoringRunPublished);
        assert_eq!(Uuid::from(event.tenant_id), tenant_b.uuid());
        assert_eq!(
            event.actor.subject_type,
            insight_audit::SubjectType::Service
        );
        assert_eq!(event.actor.id, super::super::audit::SERVICE);
        assert_eq!(event.target.target_type, super::SCORING_RUN);
        assert_eq!(
            event.target.id,
            published["run_id"].as_str().unwrap_or_default()
        );
        assert_eq!(
            event.request_id,
            event.event_id.to_string(),
            "no request: the event id stands in"
        );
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

        assert_eq!(
            source,
            serde_json::json!({"kind": "builtin", "metric_key": "tasks.closed_task"})
        );
    }

    #[tokio::test]
    async fn a_nightly_run_is_stored_by_system() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let (status, _) = send(app, "PUT", "/v1/scoring/config", Some(sample(2, 100))).await;
        assert_eq!(status, StatusCode::OK);

        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;

        assert!(ran.is_ok(), "{ran:?}");
        let run = latest_run(&state).await;
        assert_eq!(run.created_by, "system");
        assert_eq!(run.document["from"], "2026-09-04");
        assert_eq!(run.document["to"], "2026-12-03");
        assert_eq!(run.document["compare_from"], "2026-06-06");
        assert_eq!(run.document["compare_to"], "2026-09-04");
    }

    #[tokio::test]
    async fn a_manual_run_uses_the_configured_window_length() {
        let state = Arc::new(
            state()
                .with_scoring_today(day("2026-12-03"))
                .with_scoring_window_days(30)
                .with_preset_scores(PresetReadings {
                    not_applicable: rates(),
                    now: vec![engineer(MANAGER, 2.0), engineer(REPORT, 3.0)],
                    prior: vec![engineer(MANAGER, 1.0), engineer(REPORT, 1.0)],
                }),
        );
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let (status, _) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(sample(2, 100)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, created) =
            send(app, "POST", "/v1/scoring/runs", Some(serde_json::json!({}))).await;

        assert_eq!(status, StatusCode::OK, "{created}");
        let run = latest_run(&state).await;
        assert_eq!(run.document["from"], "2026-11-03");
        assert_eq!(run.document["to"], "2026-12-03");
        assert_eq!(run.document["compare_from"], "2026-10-04");
        assert_eq!(run.document["compare_to"], "2026-11-03");
    }

    #[tokio::test]
    async fn a_person_new_in_a_later_run_has_no_previous_score() {
        let state = state().with_preset_scores(PresetReadings {
            not_applicable: rates(),
            now: vec![engineer(MANAGER, 2.0), engineer(REPORT, 3.0)],
            prior: vec![engineer(MANAGER, 1.0), engineer(REPORT, 1.0)],
        });
        let first = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;
        assert!(first.is_ok(), "{first:?}");
        let state = state.with_preset_scores(PresetReadings {
            not_applicable: rates(),
            now: vec![
                engineer(MANAGER, 2.0),
                engineer(REPORT, 3.0),
                engineer(INDIRECT, 4.0),
            ],
            prior: vec![
                engineer(MANAGER, 1.0),
                engineer(REPORT, 1.0),
                engineer(INDIRECT, 1.0),
            ],
        });

        let later = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-04"),
        )
        .await;

        assert!(later.is_ok(), "{later:?}");
        let run = latest_run(&state).await;
        let ic = crate::v3::domain::scoring::IC_ROLE_ID.to_string();
        let Some(people) = run.document["reports"]
            .as_array()
            .and_then(|reports| reports.iter().find(|role| role["role_id"] == ic.as_str()))
            .and_then(|role| role["report"]["people"].as_array())
        else {
            panic!("the IC role has a report: {}", run.document);
        };
        let change = |id: &str| {
            let Some(person) = people.iter().find(|person| person["id"] == id) else {
                panic!("{id} is scored");
            };
            person["change"].clone()
        };
        assert!(change(INDIRECT).is_null(), "{people:?}");
        assert!(!change(REPORT).is_null(), "{people:?}");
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
            not_applicable: rates(),
            now: readings(2.0),
            prior: readings(1.0),
        });

        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;

        assert!(ran.is_ok(), "{ran:?}");
        let run = latest_run(&state).await;
        let window = crate::v3::api::scoring_nightly::scoring_window(day("2026-12-03"), 90);
        assert_eq!(run.document["from"], window.from.as_str());
        assert_eq!(run.document["to"], window.to.as_str());
        assert_eq!(run.document["compare_from"], window.compare_from.as_str());
        assert_eq!(run.document["compare_to"], window.compare_to.as_str());
        assert_eq!(run.document["to"], "2026-12-03");
        assert_eq!(run.document["config_version"], Value::Null);
        let pillars: Vec<&str> = run.document["reports"]
            .as_array()
            .and_then(|reports| reports.first())
            .and_then(|report| report["report"]["pillars"].as_array())
            .map(|pillars| {
                pillars
                    .iter()
                    .filter_map(|pillar| pillar["id"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            pillars,
            [
                "00000000-0000-4000-8000-0000000000d1",
                "00000000-0000-4000-8000-0000000000d2",
                "00000000-0000-4000-8000-0000000000d3",
            ]
        );
    }

    #[tokio::test]
    async fn a_nightly_run_waits_while_another_run_holds_the_slot() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let (status, _) = send(app, "PUT", "/v1/scoring/config", Some(sample(2, 100))).await;
        assert_eq!(status, StatusCode::OK);
        let held = Arc::clone(state.scoring_slots()).try_acquire_owned();
        assert!(held.is_ok());

        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;

        let Err(error) = ran else {
            panic!("the run should wait for the slot");
        };
        let status = axum::response::IntoResponse::into_response(error).status();
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert!(
            state
                .of(crate::v3::domain::access::TenantId::TEST)
                .scoring()
                .latest_run()
                .await
                .ok()
                .flatten()
                .is_none(),
            "no run is stored"
        );
    }

    fn rates() -> std::collections::HashSet<String> {
        ["git.default_branch_merge_rate", "tasks.reopen_rate"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    fn readings_of(people: &[&str]) -> PresetReadings {
        PresetReadings {
            not_applicable: rates(),
            now: people.iter().map(|person| engineer(person, 2.0)).collect(),
            prior: people.iter().map(|person| engineer(person, 1.0)).collect(),
        }
    }

    async fn an_admin_change_while_the_run_waits(state: AppState) {
        use crate::v3::domain::scoring::roles::RoleSource;

        let today = day("2026-12-03");
        let person = Uuid::now_v7().to_string();
        let state = state.with_preset_scores(readings_of(&[&person]));
        let system = Caller::admin(PersonId::new(Uuid::nil()));
        let inputs = super::read_run(&state, &system, today)
            .await
            .unwrap_or_else(|error| panic!("the run reads: {error:?}"));

        let chosen = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .create_role(&crate::v3::live_mariadb::unique("Role"))
            .await
            .unwrap_or_else(|error| panic!("the role is created: {error}"));
        state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .set_main(&person, Some(chosen.id), today)
            .await
            .unwrap_or_else(|error| panic!("the admin choice is saved: {error}"));

        let published = super::publish_run(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            inputs,
            "system",
            today,
        )
        .await;

        assert!(published.is_ok(), "{published:?}");
        let rows = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .assignments()
            .await
            .unwrap_or_else(|error| panic!("the rows load: {error}"));
        let open = crate::v3::domain::scoring::publish::open_main(&rows, &person)
            .map(|row| (row.role_id, row.source));
        let held: Vec<_> = rows.iter().filter(|row| row.person_id == person).collect();
        assert_eq!(open, Some((Some(chosen.id), RoleSource::Admin)), "{held:?}");
    }

    async fn a_run_after_a_main_role_change(state: AppState) {
        let today = day("2026-12-03");
        let person = Uuid::now_v7().to_string();
        let state = state.with_preset_scores(readings_of(&[&person]));
        let view = state.of(crate::v3::domain::access::TenantId::TEST);
        let scoring = view.scoring();
        let mut roles = Vec::new();
        for _ in 0..2 {
            let role = scoring
                .create_role(&crate::v3::live_mariadb::unique("Role"))
                .await
                .unwrap_or_else(|error| panic!("the role is created: {error}"));
            roles.push(role.id);
        }
        for (role, on) in roles.iter().zip([day("2026-11-01"), day("2026-11-02")]) {
            scoring
                .set_main(&person, Some(*role), on)
                .await
                .unwrap_or_else(|error| panic!("the main role is saved: {error}"));
        }
        let system = Caller::admin(PersonId::new(Uuid::nil()));
        let inputs = super::read_run(&state, &system, today)
            .await
            .unwrap_or_else(|error| panic!("the run reads: {error:?}"));

        let published = super::publish_run(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            inputs,
            "system",
            today,
        )
        .await;

        assert!(published.is_ok(), "{published:?}");
        let run = latest_run(&state).await;
        let held: Vec<&Value> = run.document["assignments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["person_id"] == person.as_str())
            .collect();
        assert_eq!(held.len(), 1, "should keep only the open row: {held:?}");
        assert!(held[0]["valid_to"].is_null(), "{held:?}");
        assert_eq!(held[0]["role_id"], roles[1].to_string(), "{held:?}");
    }

    #[tokio::test]
    async fn a_run_document_keeps_no_row_closed_before_the_run() {
        a_run_after_a_main_role_change(state()).await;
    }

    async fn a_role_deleted_while_the_run_waits(state: AppState) {
        let today = day("2026-12-03");
        let holder = Uuid::now_v7().to_string();
        let newcomer = Uuid::now_v7().to_string();
        let state = state.with_preset_scores(readings_of(&[&holder, &newcomer]));
        let gone = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .create_role(&crate::v3::live_mariadb::unique("Role"))
            .await
            .unwrap_or_else(|error| panic!("the role is created: {error}"));
        state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .set_main(&holder, Some(gone.id), day("2026-01-05"))
            .await
            .unwrap_or_else(|error| panic!("the main role is saved: {error}"));
        state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .add_additional(&newcomer, gone.id, day("2026-01-05"))
            .await
            .unwrap_or_else(|error| panic!("the additional role is saved: {error}"));
        let mut rule = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .rule()
            .await
            .unwrap_or_else(|error| panic!("the rule loads: {error}"));
        rule.default_role_id = Some(gone.id);
        state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .save_rule(&rule)
            .await
            .unwrap_or_else(|error| panic!("the rule is saved: {error}"));
        let system = Caller::admin(PersonId::new(Uuid::nil()));
        let inputs = super::read_run(&state, &system, today)
            .await
            .unwrap_or_else(|error| panic!("the run reads: {error:?}"));

        state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .delete_role(gone.id, today)
            .await
            .unwrap_or_else(|error| panic!("the role is deleted: {error}"));

        let published = super::publish_run(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            inputs,
            "system",
            today,
        )
        .await;

        assert!(published.is_ok(), "{published:?}");
        let rows = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .assignments()
            .await
            .unwrap_or_else(|error| panic!("the rows load: {error}"));
        let open: Vec<_> = rows
            .iter()
            .filter(|row| row.role_id == Some(gone.id) && row.valid_to.is_none())
            .collect();
        assert!(open.is_empty(), "{open:?}");
    }

    #[tokio::test]
    async fn a_run_does_not_undo_an_admin_change_made_while_it_ran() {
        an_admin_change_while_the_run_waits(state()).await;
    }

    #[tokio::test]
    async fn a_run_does_not_reopen_rows_of_a_role_deleted_while_it_ran() {
        a_role_deleted_while_the_run_waits(state()).await;
    }

    async fn a_pinned_rule_role_sent_back_to_the_rule(state: AppState) {
        use crate::v3::domain::scoring::roles::RoleSource;

        let person = Uuid::now_v7().to_string();
        let state = Arc::new(state.with_preset_scores(readings_of(&[&person])));
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let view = state.of(crate::v3::domain::access::TenantId::TEST);
        let scoring = view.scoring();
        let chosen = scoring
            .create_role(&crate::v3::live_mariadb::unique("Role"))
            .await
            .unwrap_or_else(|error| panic!("the role is created: {error}"));
        let formula = serde_json::to_value(crate::v3::domain::scoring::default_formula())
            .unwrap_or_else(|error| panic!("the formula encodes: {error}"));
        scoring
            .insert_config(
                chosen.id,
                crate::v3::domain::scoring::IC_FORMULA_ID,
                &formula,
                "admin",
                None,
            )
            .await
            .unwrap_or_else(|error| panic!("the formula is saved: {error}"));
        let mut rule = scoring
            .rule()
            .await
            .unwrap_or_else(|error| panic!("the rule loads: {error}"));
        rule.default_role_id = Some(chosen.id);
        scoring
            .save_rule(&rule)
            .await
            .unwrap_or_else(|error| panic!("the rule is saved: {error}"));

        scoring
            .set_main(&person, Some(chosen.id), day("2026-01-05"))
            .await
            .unwrap_or_else(|error| panic!("the admin pin is saved: {error}"));
        let rows = scoring
            .assignments()
            .await
            .unwrap_or_else(|error| panic!("the rows load: {error}"));
        let Some(pinned) = crate::v3::domain::scoring::publish::open_main(&rows, &person).cloned()
        else {
            panic!("the pin opens a main row: {rows:?}");
        };
        let first = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;
        assert!(first.is_ok(), "{first:?}");

        let cleared = scoring.clear_main(&person).await;
        assert!(matches!(cleared, Ok(true)), "{cleared:?}");

        let (status, between) = send(
            app.clone(),
            "GET",
            &format!("/v1/scoring?person={person}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{between}");
        assert_eq!(between["person"]["scored"], true, "{between}");

        let next = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-04"),
        )
        .await;
        assert!(next.is_ok(), "{next:?}");

        let rows = scoring
            .assignments()
            .await
            .unwrap_or_else(|error| panic!("the rows load: {error}"));
        let open = crate::v3::domain::scoring::publish::open_main(&rows, &person);
        assert_eq!(
            open.map(|row| (row.id, row.valid_from, row.source)),
            Some((pinned.id, pinned.valid_from, RoleSource::Default)),
            "{rows:?}"
        );

        let (status, after) = send(app, "GET", &format!("/v1/scoring?person={person}"), None).await;
        assert_eq!(status, StatusCode::OK, "{after}");
        assert!(!after["person"]["change"].is_null(), "{after}");
    }

    #[tokio::test]
    async fn sending_an_admin_pin_back_to_the_rule_keeps_the_row_and_the_previous_score() {
        a_pinned_rule_role_sent_back_to_the_rule(state()).await;
    }

    mod mariadb {
        use std::sync::Arc;

        use uuid::Uuid;

        use super::{
            a_formula_id_in_another_spelling_links_the_saved_formula,
            a_pinned_rule_role_sent_back_to_the_rule, a_role_deleted_while_the_run_waits,
            a_run_after_a_main_role_change, an_admin_change_while_the_run_waits, day, readings_of,
            state,
        };
        use crate::v3::api::AppState;
        use crate::v3::domain::access::{Caller, PersonId};
        use crate::v3::store::scoring::MariaScoring;

        async fn on_mariadb() -> Option<AppState> {
            let db = crate::v3::live_mariadb::database_or_skip().await?;

            Some(state().with_scoring(Arc::new(MariaScoring::new(
                db,
                90,
                crate::v3::domain::access::TenantId::TEST,
            ))))
        }

        #[tokio::test]
        async fn a_run_does_not_undo_an_admin_change_made_while_it_ran() {
            let Some(state) = on_mariadb().await else {
                return;
            };
            let _turn = crate::v3::live_mariadb::TURN.lock().await;

            an_admin_change_while_the_run_waits(state).await;
        }

        #[tokio::test]
        async fn a_run_does_not_reopen_rows_of_a_role_deleted_while_it_ran() {
            let Some(state) = on_mariadb().await else {
                return;
            };
            let _turn = crate::v3::live_mariadb::TURN.lock().await;

            a_role_deleted_while_the_run_waits(state).await;
        }

        #[tokio::test]
        async fn a_formula_id_in_another_spelling_links_the_saved_formula_in_mariadb() {
            let Some(state) = on_mariadb().await else {
                return;
            };
            let _turn = crate::v3::live_mariadb::TURN.lock().await;

            a_formula_id_in_another_spelling_links_the_saved_formula(state).await;
        }

        #[tokio::test]
        async fn a_run_document_keeps_no_row_closed_before_the_run() {
            let Some(state) = on_mariadb().await else {
                return;
            };
            let _turn = crate::v3::live_mariadb::TURN.lock().await;

            a_run_after_a_main_role_change(state).await;
        }

        #[tokio::test]
        async fn a_run_that_is_not_stored_changes_no_role_row() {
            let Some(state) = on_mariadb().await else {
                return;
            };
            let _turn = crate::v3::live_mariadb::TURN.lock().await;
            let today = day("2026-12-03");
            let person = Uuid::now_v7().to_string();
            let state = state.with_preset_scores(readings_of(&[&person]));
            let view = state.of(crate::v3::domain::access::TenantId::TEST);
            let scoring = view.scoring();
            let given = scoring
                .create_role(&crate::v3::live_mariadb::unique("Role"))
                .await
                .unwrap_or_else(|error| panic!("the role is created: {error}"));
            let mut rule = scoring
                .rule()
                .await
                .unwrap_or_else(|error| panic!("the rule loads: {error}"));
            rule.default_role_id = Some(given.id);
            scoring
                .save_rule(&rule)
                .await
                .unwrap_or_else(|error| panic!("the rule is saved: {error}"));
            let system = Caller::admin(PersonId::new(Uuid::nil()));
            let inputs = super::super::read_run(&state, &system, today)
                .await
                .unwrap_or_else(|error| panic!("the run reads: {error:?}"));
            let longer_than_the_column = "a".repeat(37);

            let published = super::super::publish_run(
                &state,
                crate::v3::domain::access::TenantId::TEST,
                inputs,
                &longer_than_the_column,
                today,
            )
            .await;

            assert!(published.is_err(), "{published:?}");
            let rows = scoring
                .assignments()
                .await
                .unwrap_or_else(|error| panic!("the rows load: {error}"));
            let held: Vec<_> = rows.iter().filter(|row| row.person_id == person).collect();
            assert!(held.is_empty(), "{held:?}");
        }

        #[tokio::test]
        async fn sending_an_admin_pin_back_to_the_rule_keeps_the_row_and_the_previous_score() {
            let Some(state) = on_mariadb().await else {
                return;
            };
            let _turn = crate::v3::live_mariadb::TURN.lock().await;

            a_pinned_rule_role_sent_back_to_the_rule(state).await;
        }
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
        let run = serde_json::json!({});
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
            Some(serde_json::json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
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
        let (status, published) = send(app, "GET", "/v1/scoring", None).await;
        assert_eq!(status, StatusCode::OK, "{published}");
        assert_eq!(published["scored"], 3, "{published}");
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
    }

    #[test]
    fn each_factor_read_asks_for_at_most_50_metrics_and_1000_people() {
        let keys: Vec<String> = (0..96).map(|index| format!("git.m{index}")).collect();
        let people: Vec<super::PersonId> = (0..1001_u128)
            .map(|index| super::PersonId::new(Uuid::from_u128(index + 1)))
            .collect();

        let requests =
            super::factor_requests(&keys, &HashSet::new(), &people, "2026-06-06", "2026-07-05");

        assert_eq!(requests.len(), 4);
        let mut asked = Vec::new();
        for request in &requests {
            let metrics = request.body["metrics"].as_array().map_or(0, Vec::len);
            let ids = request.body["entity"]["ids"].as_array().map_or(0, Vec::len);
            assert!((1..=50).contains(&metrics), "{metrics} metrics");
            assert!((1..=1000).contains(&ids), "{ids} people");
            assert_eq!(request.people.len(), ids, "the typed people match the body");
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
    fn a_factor_read_asks_source_presence_only_for_a_less_is_better_metric() {
        let formula = crate::v3::domain::scoring::default_formula();
        let (keys, _) = crate::v3::domain::scoring::referenced_metrics(&formula);
        let presence: HashSet<String> =
            crate::v3::domain::scoring::less_is_better_builtins(&formula)
                .into_iter()
                .collect();
        let people = [super::PersonId::new(Uuid::from_u128(1))];

        let requests =
            super::factor_requests(&keys, &presence, &people, "2026-06-06", "2026-07-05");

        let asked: HashSet<&str> = requests
            .iter()
            .flat_map(|request| super::presence_keys(&request.body))
            .collect();
        assert_eq!(
            asked,
            HashSet::from(["tasks.stale_in_progress", "tasks.reopen_rate"])
        );
    }

    fn presence_body(key: &str, people: &[&str]) -> Value {
        serde_json::json!({
            "entity": {"type": "person", "ids": people},
            "metrics": [{
                "metric_key": key,
                "views": [{"view": "period"}, {"view": "source_presence"}]
            }]
        })
    }

    fn asked_people(people: &[&str]) -> Vec<PersonId> {
        people
            .iter()
            .map(|id| PersonId::parse(id).unwrap_or_else(|| panic!("a person id: {id}")))
            .collect()
    }

    fn presence_answer(key: &str, rows: &Value) -> Value {
        serde_json::json!({
            "metrics": [{
                "metric_key": key,
                "views": [
                    {"view": "period", "values": []},
                    {"view": "source_presence", "values": rows}
                ]
            }]
        })
    }

    #[test]
    fn a_person_whose_source_has_no_row_reads_no_source_rows() {
        let body = presence_body("tasks.stale_in_progress", &[MANAGER, REPORT]);
        let answer = serde_json::json!({
            "metrics": [{
                "metric_key": "tasks.stale_in_progress",
                "views": [
                    {"view": "period", "values": []},
                    {"view": "source_presence", "values": [
                        {"entity_id": MANAGER, "present": true},
                        {"entity_id": REPORT, "present": false}
                    ]}
                ]
            }]
        });

        let absent = super::no_source_rows(&answer, &body, &asked_people(&[MANAGER, REPORT]))
            .unwrap_or_default();

        assert_eq!(
            absent,
            vec![super::NoSourceRows {
                person: REPORT.to_owned(),
                key: "builtin:tasks.stale_in_progress".to_owned(),
            }]
        );
    }

    #[test]
    fn a_source_with_no_relation_yet_reads_no_source_rows_for_every_asked_person() {
        let body = presence_body("tasks.stale_in_progress", &[MANAGER, REPORT]);
        let answer = serde_json::json!({
            "metrics": [{
                "metric_key": "tasks.stale_in_progress",
                "views": [
                    {"view": "not_ready", "reason": "SOURCE_RELATION_MISSING"},
                    {"view": "not_ready", "reason": "SOURCE_RELATION_MISSING"}
                ]
            }]
        });

        let absent = super::no_source_rows(&answer, &body, &asked_people(&[MANAGER, REPORT]))
            .unwrap_or_default();

        let people: Vec<&str> = absent.iter().map(|row| row.person.as_str()).collect();
        assert_eq!(people, vec![MANAGER, REPORT]);
    }

    #[test]
    fn an_answer_without_the_presence_view_refuses_the_factor_read() {
        let body = presence_body("tasks.stale_in_progress", &[MANAGER]);
        let answer = serde_json::json!({
            "metrics": [{
                "metric_key": "tasks.stale_in_progress",
                "views": [{"view": "period", "values": []}]
            }]
        });

        let Err(failure) = super::no_source_rows(&answer, &body, &asked_people(&[MANAGER])) else {
            panic!("an answer without the presence view should refuse the read");
        };

        assert_eq!(failure.metric_key, "tasks.stale_in_progress");
        assert_eq!(failure.code, "missing_source_presence");
    }

    #[test]
    fn a_presence_view_that_misses_an_asked_person_refuses_the_factor_read() {
        let key = "tasks.stale_in_progress";
        let body = presence_body(key, &[MANAGER, REPORT]);
        let answer = presence_answer(
            key,
            &serde_json::json!([{"entity_id": MANAGER, "present": true}]),
        );

        let Err(failure) = super::no_source_rows(&answer, &body, &asked_people(&[MANAGER, REPORT]))
        else {
            panic!("a view that misses an asked person should refuse the read");
        };

        assert_eq!(failure.metric_key, key);
        assert_eq!(failure.code, "incomplete_source_presence");
    }

    #[test]
    fn a_presence_row_that_does_not_parse_refuses_the_factor_read() {
        let key = "tasks.stale_in_progress";
        let body = presence_body(key, &[MANAGER]);
        let cases = [
            (
                "present is not a boolean",
                serde_json::json!([{"entity_id": MANAGER, "present": "false"}]),
            ),
            (
                "present is missing",
                serde_json::json!([{"entity_id": MANAGER}]),
            ),
            (
                "entity_id is not a person id",
                serde_json::json!([{"entity_id": "manager", "present": false}]),
            ),
            (
                "values is not a list",
                serde_json::json!({"entity_id": MANAGER, "present": false}),
            ),
        ];

        for (case, rows) in cases {
            let answer = presence_answer(key, &rows);

            let Err(failure) = super::no_source_rows(&answer, &body, &asked_people(&[MANAGER]))
            else {
                panic!("should refuse: {case}");
            };

            assert_eq!(failure.metric_key, key, "{case}");
            assert_eq!(failure.code, "malformed_source_presence", "{case}");
        }
    }

    #[test]
    fn only_an_asked_person_with_no_present_row_reads_no_source_rows() {
        let key = "tasks.stale_in_progress";
        let body = presence_body(key, &[MANAGER, REPORT]);
        let answer = presence_answer(
            key,
            &serde_json::json!([
                {"entity_id": MANAGER, "present": true},
                {"entity_id": REPORT, "present": false},
                {"entity_id": STRANGER, "present": false}
            ]),
        );

        let absent = super::no_source_rows(&answer, &body, &asked_people(&[MANAGER, REPORT]))
            .unwrap_or_else(|failure| panic!("the view lists each asked person: {failure:?}"));

        let people: Vec<&str> = absent.iter().map(|row| row.person.as_str()).collect();
        assert_eq!(people, vec![REPORT]);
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

    fn every_metric_not_applicable() -> Value {
        let Ok(mut body) = serde_json::to_value(crate::v3::domain::scoring::default_formula())
        else {
            panic!("the default formula encodes");
        };
        let Some(pillars) = body["pillars"].as_array_mut() else {
            panic!("the formula has pillars");
        };
        for pillar in pillars {
            let Some(metrics) = pillar["metrics"].as_array_mut() else {
                continue;
            };
            for metric in metrics {
                metric["no_value"] = serde_json::json!("not_applicable");
            }
        }
        body
    }

    fn metric_named<'a>(person: &'a Value, label: &str) -> &'a Value {
        let Some(pillars) = person["pillars"].as_array() else {
            panic!("the person has pillars: {person}");
        };
        for pillar in pillars {
            let Some(metrics) = pillar["metrics"].as_array() else {
                continue;
            };
            for metric in metrics {
                if metric["label"] == label {
                    return metric;
                }
            }
        }
        panic!("the person has no metric {label}: {person}");
    }

    fn strip_score_fields(value: &mut Value) {
        match value {
            Value::Object(map) => {
                map.remove("engine_version");
                map.remove("no_data");
                map.remove("applicable");
                map.remove("share");
                map.remove("no_value");
                for child in map.values_mut() {
                    strip_score_fields(child);
                }
            }
            Value::Array(items) => {
                for item in items {
                    strip_score_fields(item);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }
    }

    #[tokio::test]
    async fn a_person_with_no_scoring_metric_reads_no_data_on_the_profile_and_the_list() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let (status, saved) = send(
            app.clone(),
            "PUT",
            "/v1/scoring/config",
            Some(every_metric_not_applicable()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        let (status, config) = send(app.clone(), "GET", "/v1/scoring/config", None).await;
        assert_eq!(status, StatusCode::OK, "{config}");
        assert_eq!(
            config["config"]["pillars"][0]["metrics"][0]["no_value"], "not_applicable",
            "{config}"
        );
        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;
        assert!(ran.is_ok(), "{ran:?}");

        let (status, detail) = send(
            app.clone(),
            "GET",
            &format!("/v1/scoring?person={REPORT}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        let person = &detail["person"];
        assert_eq!(person["no_data"], true, "{person}");
        assert_eq!(person["scored"], false, "{person}");
        assert!(person["score"].is_null(), "{person}");
        assert!(person["band"].is_null(), "{person}");
        assert!(person["rank"].is_null(), "{person}");
        assert!(person["change"].is_null(), "{person}");
        let Some(pillars) = person["pillars"].as_array() else {
            panic!("the profile keeps the pillars: {person}");
        };
        assert!(!pillars.is_empty());
        for pillar in pillars {
            assert_eq!(pillar["applicable"], false, "{pillar}");
            assert!(pillar["share"].is_null(), "{pillar}");
            assert_eq!(pillar["points"], 0, "{pillar}");
        }

        let role = crate::v3::domain::scoring::IC_ROLE_ID;
        let (status, list) = send(app, "GET", &format!("/v1/scoring?role={role}"), None).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["scored"], 0, "{list}");
        let Some(people) = list["people"].as_array() else {
            panic!("the list has people: {list}");
        };
        let Some(row) = people.iter().find(|row| row["person_id"] == REPORT) else {
            panic!("the person stays on the list: {list}");
        };
        assert_eq!(row["no_data"], true, "{row}");
        assert!(row["score"].is_null(), "{row}");
        assert!(row["band"].is_null(), "{row}");
        assert!(row["rank"].is_null(), "{row}");
        let Some(columns) = row["pillars"].as_array() else {
            panic!("the row keeps pillar columns: {row}");
        };
        assert!(columns.iter().all(|pillar| pillar["applicable"] == false));
    }

    #[tokio::test]
    async fn a_stated_rule_replaces_the_calculation_on_the_next_run() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let Ok(mut formula) = serde_json::to_value(crate::v3::domain::scoring::default_formula())
        else {
            panic!("the default formula encodes");
        };
        let Some(pillars) = formula["pillars"].as_array_mut() else {
            panic!("the formula has pillars");
        };
        for pillar in pillars.iter_mut() {
            let Some(metrics) = pillar["metrics"].as_array_mut() else {
                continue;
            };
            for metric in metrics {
                if metric["label"] == "PR merge rate" {
                    metric["no_value"] = serde_json::json!("zero");
                }
            }
        }
        let (status, saved) = send(app.clone(), "PUT", "/v1/scoring/config", Some(formula)).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;
        assert!(ran.is_ok(), "{ran:?}");

        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        let metric = metric_named(&detail["person"], "PR merge rate");
        assert_eq!(metric["no_value"], "zero", "{metric}");
        assert_eq!(metric["applicable"], true, "{metric}");
        assert_eq!(metric["raw"], 0.0, "{metric}");
        assert_eq!(metric["percentile"], 0.0, "{metric}");
        assert!(metric["share"].as_f64().is_some(), "{metric}");
    }

    #[tokio::test]
    async fn an_unknown_no_value_is_refused() {
        let app = register_routes(
            axum::Router::new(),
            &OpenApiRegistryImpl::new(),
            &Arc::new(state()),
        );
        let Ok(mut formula) = serde_json::to_value(crate::v3::domain::scoring::default_formula())
        else {
            panic!("the default formula encodes");
        };
        formula["pillars"][0]["metrics"][0]["no_value"] = serde_json::json!("maybe");

        let (status, body) = send(app, "PUT", "/v1/scoring/config", Some(formula)).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }

    #[tokio::test]
    async fn a_run_stores_and_answers_the_engine_version_that_made_it() {
        let engine_version = crate::v3::domain::scoring::calculate::ENGINE_VERSION;
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);

        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;

        assert!(ran.is_ok(), "{ran:?}");
        let stored = latest_run(&state).await.document;
        assert_eq!(stored["engine_version"], engine_version, "{stored}");
        let (status, list) = send(app.clone(), "GET", "/v1/scoring", None).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["engine_version"], engine_version, "{list}");
        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(detail["engine_version"], engine_version, "{detail}");
    }

    #[tokio::test]
    async fn a_stored_run_without_the_new_fields_still_reads() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;
        assert!(ran.is_ok(), "{ran:?}");
        let current = latest_run(&state).await;
        let kept = current.document["reports"][0]["report"]["people"][0]["score"].clone();
        let mut old = current.document.clone();
        strip_score_fields(&mut old);
        assert!(
            old["reports"][0]["report"]["people"][0]
                .get("no_data")
                .is_none()
        );
        let encoded = crate::v3::store::scoring::EncodedRun::encode(&old)
            .unwrap_or_else(|error| panic!("{error}"));
        let inserted = state
            .of(crate::v3::domain::access::TenantId::TEST)
            .scoring()
            .insert_run("legacy-run", &encoded, MANAGER)
            .await;
        assert!(inserted.is_ok(), "{inserted:?}");

        let (status, detail) = send(
            app.clone(),
            "GET",
            &format!("/v1/scoring?person={REPORT}"),
            None,
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{detail}");
        assert!(detail["engine_version"].is_null(), "{detail}");
        assert_eq!(detail["person"]["no_data"], false, "{detail}");
        assert!(detail["person"]["score"].is_number(), "{detail}");
        let metric = &detail["person"]["pillars"][0]["metrics"][0];
        assert!(metric["share"].is_null(), "{metric}");
        assert_eq!(metric["applicable"], true, "{metric}");
        assert_eq!(metric["no_value"], "zero", "{metric}");
        assert!(kept.is_number() || kept.is_null());

        let role = crate::v3::domain::scoring::IC_ROLE_ID;
        let (status, list) = send(app, "GET", &format!("/v1/scoring?role={role}"), None).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert!(list["engine_version"].is_null(), "{list}");
        let Some(people) = list["people"].as_array() else {
            panic!("the list has people: {list}");
        };
        assert!(!people.is_empty(), "{list}");
        for row in people {
            assert_eq!(row["no_data"], false, "{row}");
            let Some(pillars) = row["pillars"].as_array() else {
                panic!("the row has pillars: {row}");
            };
            assert!(!pillars.is_empty(), "{row}");
            for pillar in pillars {
                assert_eq!(pillar["applicable"], true, "{pillar}");
            }
        }
    }

    #[tokio::test]
    async fn a_night_run_uses_the_calculation_rule_with_no_manual_edit() {
        let state = Arc::new(state());
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;
        assert!(ran.is_ok(), "{ran:?}");

        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;

        assert_eq!(status, StatusCode::OK, "{detail}");
        let person = &detail["person"];
        assert_eq!(person["no_data"], false, "{person}");
        assert_eq!(person["scored"], true, "{person}");
        assert!(person["score"].is_number(), "{person}");
        let closed = metric_named(person, "Tasks closed");
        assert_eq!(closed["no_value"], "zero", "{closed}");
        assert_eq!(closed["raw"], 0.0, "{closed}");
        assert_eq!(closed["percentile"], 0.0, "{closed}");
        assert_eq!(closed["applicable"], true, "{closed}");
        assert_eq!(closed["median"], 0.0, "{closed}");
        let rate = metric_named(person, "PR merge rate");
        assert_eq!(rate["no_value"], "not_applicable", "{rate}");
        assert_eq!(rate["applicable"], false, "{rate}");
        assert!(rate["raw"].is_null(), "{rate}");
        assert!(rate["share"].is_null(), "{rate}");
        assert!(rate["percentile"].is_null(), "{rate}");
    }

    #[tokio::test]
    async fn an_empty_directory_publishes_the_night_run() {
        let manager = Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil());
        let state = Arc::new(
            AppState::new(
                Warehouse::for_tests(
                    insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                        "http://clickhouse.invalid",
                        "insight",
                    )),
                    People::new("identity"),
                ),
                Arc::new(MemoryDefinitions::new()),
                ChatClient::keyless(),
                IdentityClient::admin(manager).with_administrators(&[]),
                crate::v3::api::Datasets::offline("http://offline.invalid"),
                Catalog::fixed(Vec::new()),
            )
            .with_test_bearer("Bearer test-token"),
        );
        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;
        assert!(ran.is_ok(), "{ran:?}");
        let stored = latest_run(&state).await;
        let Some(reports) = stored.document["reports"].as_array() else {
            panic!("the run has reports: {}", stored.document);
        };
        assert!(!reports.is_empty(), "{}", stored.document);
        for report in reports {
            let people = report["report"]["people"].as_array();
            assert_eq!(people.map(Vec::len), Some(0), "{report}");
        }
    }

    #[test]
    fn a_personal_count_is_zero_and_a_personal_average_or_ratio_is_not_applicable() {
        use crate::v3::domain::personal::Calculation;
        use crate::v3::domain::scoring::NoValue;

        assert_eq!(super::personal_no_value(Calculation::Count), NoValue::Zero);
        assert_eq!(super::personal_no_value(Calculation::Sum), NoValue::Zero);
        assert_eq!(
            super::personal_no_value(Calculation::CountDistinct),
            NoValue::Zero
        );
        assert_eq!(
            super::personal_no_value(Calculation::Avg),
            NoValue::NotApplicable
        );
        assert_eq!(
            super::personal_no_value(Calculation::Ratio),
            NoValue::NotApplicable
        );
        assert_eq!(
            super::personal_no_value(Calculation::Percent),
            NoValue::NotApplicable
        );
    }

    #[tokio::test]
    async fn a_night_run_reads_the_calculation_from_analytics() {
        let url = serve_analytics(true, true);
        let state = Arc::new(live_scores(url));
        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;
        assert!(ran.is_ok(), "{ran:?}");
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);
        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        let closed = metric_named(&detail["person"], "Tasks closed");
        assert_eq!(closed["no_value"], "zero", "{closed}");
        assert_eq!(closed["raw"], 0.0, "{closed}");
        assert_eq!(closed["applicable"], true, "{closed}");
        let rate = metric_named(&detail["person"], "PR merge rate");
        assert_eq!(rate["no_value"], "not_applicable", "{rate}");
        assert_eq!(rate["applicable"], false, "{rate}");
        assert!(rate["raw"].is_null(), "{rate}");
    }

    #[tokio::test]
    async fn a_night_run_gives_n_a_to_stale_work_when_the_task_source_has_no_row() {
        let url = serve_analytics(true, false);
        let state = Arc::new(live_scores(url));
        let ran = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await;
        assert!(ran.is_ok(), "{ran:?}");
        let app = register_routes(axum::Router::new(), &OpenApiRegistryImpl::new(), &state);

        let (status, detail) =
            send(app, "GET", &format!("/v1/scoring?person={REPORT}"), None).await;

        assert_eq!(status, StatusCode::OK, "{detail}");
        let stale_work = metric_named(&detail["person"], "Stale in progress");
        assert_eq!(stale_work["no_value"], "zero", "{stale_work}");
        assert_eq!(stale_work["applicable"], false, "{stale_work}");
        assert!(stale_work["raw"].is_null(), "{stale_work}");
        assert!(stale_work["share"].is_null(), "{stale_work}");
        let closed = metric_named(&detail["person"], "Tasks closed");
        assert_eq!(closed["raw"], 0.0, "{closed}");
        assert_eq!(closed["applicable"], true, "{closed}");
    }

    #[tokio::test]
    async fn a_night_run_stops_when_analytics_omits_the_calculation() {
        let url = serve_analytics(false, true);
        let state = live_scores(url);
        let Err(error) = crate::v3::api::scoring_nightly::run_nightly(
            &state,
            crate::v3::domain::access::TenantId::TEST,
            day("2026-12-03"),
        )
        .await
        else {
            panic!("a missing calculation stops the run");
        };
        let text = format!("{error:?}");
        assert_eq!(error.status_code(), 500, "{text}");
        assert!(
            text.contains("tasks.closed_task") || text.contains("cannot read the calculation"),
            "{text}"
        );
    }

    #[derive(Debug)]
    struct StandIn {
        include_computation: bool,
        source_rows: bool,
    }

    #[async_trait::async_trait]
    impl crate::v3::host::MetricResults for StandIn {
        async fn metric_results(
            &self,
            _tenant: Uuid,
            body: Value,
        ) -> Result<Value, toolkit_canonical_errors::CanonicalError> {
            let people = body["entity"]["ids"].clone();
            let metrics = body
                .get("metrics")
                .and_then(Value::as_array)
                .map(|metrics| {
                    metrics
                        .iter()
                        .filter_map(|metric| {
                            let key = metric.get("metric_key")?.as_str()?;
                            let kind = if key == "git.default_branch_merge_rate"
                                || key == "tasks.reopen_rate"
                            {
                                "ratio"
                            } else {
                                "sum"
                            };
                            let views: Vec<Value> = metric["views"]
                                .as_array()?
                                .iter()
                                .map(|view| answered_view(view, &people, self.source_rows))
                                .collect();
                            let mut row = serde_json::json!({
                                "metric_key": key,
                                "views": views,
                            });
                            if self.include_computation {
                                row["computation"] = serde_json::json!(kind);
                            }
                            Some(row)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            Ok(serde_json::json!({ "metrics": metrics }))
        }
    }

    fn serve_analytics(include_computation: bool, source_rows: bool) -> Arc<toolkit::ClientHub> {
        let hub = Arc::new(toolkit::ClientHub::new());
        hub.register::<dyn crate::v3::host::MetricResults>(Arc::new(StandIn {
            include_computation,
            source_rows,
        }));
        hub
    }

    fn answered_view(view: &Value, people: &Value, source_rows: bool) -> Value {
        if view["view"] != "source_presence" {
            return serde_json::json!({ "view": "period", "values": [] });
        }
        let values: Vec<Value> = people
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|id| serde_json::json!({ "entity_id": id, "present": source_rows }))
            .collect();
        serde_json::json!({ "view": "source_presence", "values": values })
    }

    fn live_scores(analytics: Arc<toolkit::ClientHub>) -> AppState {
        let manager = Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil());
        let report = Uuid::parse_str(REPORT).unwrap_or(Uuid::nil());
        AppState::new(
            Warehouse::for_tests(
                insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                    "http://clickhouse.invalid",
                    "insight",
                )),
                People::new("identity"),
            ),
            Arc::new(MemoryDefinitions::new()),
            ChatClient::keyless(),
            IdentityClient::admin(manager)
                .with_administrators(&[report])
                .with_names(&[(report, "Bea Report")])
                .with_reports(true),
            crate::v3::api::Datasets::offline("http://offline.invalid"),
            Catalog::fixed(Vec::new()),
        )
        .with_host(analytics)
        .with_test_bearer("Bearer test-token")
    }

    #[tokio::test]
    async fn a_personal_metric_whose_calculation_cannot_be_read_names_the_metric() {
        use crate::v3::domain::access::{Grantee, Level};
        use crate::v3::domain::definition::{
            DefinitionId, DefinitionKind, DefinitionLabel, Definitions as _,
        };
        use crate::v3::domain::personal::{
            Direction, MetricFormat, PersonalSettings, PersonalSettingsStore as _,
        };
        use crate::v3::domain::sharing::{Grants as _, Shared};

        let metric_id = "broken-lines";
        let definitions = Arc::new(MemoryDefinitions::new());
        let id =
            DefinitionId::parse(metric_id).unwrap_or_else(|error| panic!("the id parses: {error}"));
        let label = DefinitionLabel::parse("Broken lines")
            .unwrap_or_else(|error| panic!("the label parses: {error}"));
        definitions
            .create(DefinitionKind::Metric, &id, &label, &serde_json::json!({}))
            .await
            .unwrap_or_else(|error| panic!("the metric is stored: {error}"));
        let settings = PersonalSettings {
            person_field: "author".to_owned(),
            value_field: "lines".to_owned(),
            unit: None,
            format: MetricFormat::Number,
            direction: Direction::HigherIsBetter,
            description: "Lines".to_owned(),
            record_columns: None,
        };
        assert!(
            definitions
                .set_personal(&id, Some(&settings))
                .await
                .unwrap_or_else(|error| panic!("the settings are stored: {error}")),
        );
        let by = PersonId::parse(MANAGER).unwrap_or_else(|| panic!("the manager id parses"));
        definitions
            .grant(Shared::Metric(&id), Grantee::Everyone, Level::Viewer, by)
            .await
            .unwrap_or_else(|error| panic!("the grant is stored: {error}"));

        let state = AppState::new(
            Warehouse::for_tests(
                insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                    "http://clickhouse.invalid",
                    "insight",
                )),
                People::new("identity"),
            ),
            definitions,
            ChatClient::keyless(),
            IdentityClient::admin(Uuid::parse_str(MANAGER).unwrap_or(Uuid::nil())),
            crate::v3::api::Datasets::offline("http://offline.invalid"),
            Catalog::fixed(Vec::new()),
        );
        let person = PersonId::parse(REPORT).unwrap_or_else(|| panic!("the report id parses"));
        let Err(error) = super::read_personal(
            &state,
            &Caller::admin(by),
            &[metric_id.to_owned()],
            &[person],
            "2026-09-01",
            "2026-12-01",
        )
        .await
        else {
            panic!("a personal metric with no calculation refuses the run");
        };
        let text = format!("{error:?}");
        assert!(
            text.contains(metric_id),
            "the error names the metric: {text}"
        );
    }

    #[test]
    fn a_metric_with_no_calculation_refuses_the_read_and_names_the_metric() {
        let missing = serde_json::json!({
            "metrics": [{ "metric_key": "tasks.closed_task", "views": [] }]
        });
        let Err(failure) = super::computations_of(&missing, &["tasks.closed_task".to_owned()])
        else {
            panic!("a missing calculation refuses the read");
        };
        assert_eq!(failure.metric_key, "tasks.closed_task");

        let unknown = serde_json::json!({
            "metrics": [{ "metric_key": "tasks.closed_task", "computation": "maybe" }]
        });
        let Err(failure) = super::computations_of(&unknown, &["tasks.closed_task".to_owned()])
        else {
            panic!("an unknown calculation refuses the read");
        };
        assert_eq!(failure.metric_key, "tasks.closed_task");
    }

    fn member_state(identity: IdentityClient) -> AppState {
        AppState::new(
            Warehouse::for_tests(
                insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                    "http://clickhouse.invalid",
                    "insight",
                )),
                People::new("identity"),
            ),
            Arc::new(MemoryDefinitions::new()),
            ChatClient::keyless(),
            identity,
            crate::v3::api::Datasets::offline("http://offline.invalid"),
            Catalog::fixed(Vec::new()),
        )
        .with_preset_scores(PresetReadings {
            not_applicable: rates(),
            now: vec![input(MANAGER, 1.0), input(REPORT, 2.0)],
            prior: Vec::new(),
        })
    }
}

#[cfg(test)]
#[path = "scoring_service_tests.rs"]
mod service_tests;
