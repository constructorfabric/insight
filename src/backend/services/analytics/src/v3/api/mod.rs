use std::sync::Arc;

use authenticator_sdk::Bearer;
use axum::Router;
use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::http::{Extensions, HeaderMap};
use toolkit::api::{OpenApiInfo, OpenApiRegistry, OpenApiRegistryImpl};
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;

pub(crate) mod admission;
pub(crate) mod alert_jobs;
pub(crate) mod alerts;
pub(crate) mod audit;
pub(crate) mod chat;
pub(crate) mod dashboard_widgets;
pub(crate) mod data_write;
pub(crate) mod datasets;
pub(crate) mod definitions;
pub(crate) mod duplicate;
mod errors;
pub(crate) mod folders;
pub(crate) mod metric_drilldown;
pub(crate) mod metric_run;
pub(crate) mod personal_metrics;
pub(crate) mod pins;
pub(crate) mod raw_data;
pub(crate) mod scoring;
pub(crate) mod scoring_nightly;
pub(crate) mod sharing;
pub(crate) mod tables;
pub(crate) mod tags;

use admission::IngestAdmission;

use crate::v3::chat::ChatClient;
use crate::v3::domain::access::{Caller, TenantId};
use crate::v3::domain::alerts::delivery::{Deliveries, Provider};
use crate::v3::domain::alerts::rule::AlertStore;
use crate::v3::domain::alerts::schedule::AlertSchedule;
use crate::v3::domain::alerts::{Destinations, Limits};
use crate::v3::domain::folders::{DefinitionStore, Folders};
use crate::v3::domain::pins::Pins;
use crate::v3::domain::query::metric_query::{MetricRunner, Warehouse};
use crate::v3::domain::record_link::RecordLinks;
use crate::v3::domain::tags::Tags;
use crate::v3::store::Tenants;
use crate::v3::store::catalog::Catalog;
use crate::v3::store::dataset_tables::DatasetTables;
use crate::v3::store::identity::IdentityClient;

pub(crate) const ADMIN_ONLY: &str = "admin role required for this operation";

pub(crate) const UNIDENTIFIED: &str = "the caller could not be identified";

#[derive(Debug, Clone)]
pub(crate) struct Authenticated {
    ctx: SecurityContext,
    authorization: HeaderMap,
    request_id: String,
}

impl Authenticated {
    pub(crate) fn from_parts(
        extensions: &Extensions,
        headers: &HeaderMap,
    ) -> Result<Self, CanonicalError> {
        let Some(ctx) = extensions.get::<SecurityContext>().cloned() else {
            return Self::without_context(headers);
        };
        // SAFETY: the host inserts an anonymous context on routes it serves without auth.
        if ctx.is_anonymous() {
            return Err(unauthenticated());
        }
        Ok(Self {
            ctx,
            authorization: authorization_of(headers),
            request_id: insight_log_context::correlation_id(headers).to_owned(),
        })
    }

    pub(crate) fn context(&self) -> &SecurityContext {
        &self.ctx
    }

    pub(crate) fn request_id(&self) -> &str {
        &self.request_id
    }

    pub(crate) fn bearer(&self) -> Result<Bearer, CanonicalError> {
        Bearer::forwarded(&self.authorization)
    }

    #[cfg(test)]
    pub(crate) const TEST_TENANT: uuid::Uuid = TenantId::TEST.uuid();

    #[cfg(not(test))]
    fn without_context(_headers: &HeaderMap) -> Result<Self, CanonicalError> {
        Err(unauthenticated())
    }

    // INVARIANT: stands in for the host's authn layer in router tests; production has no fallback.
    #[cfg(test)]
    #[expect(clippy::unnecessary_wraps, reason = "mirrors the production signature")]
    fn without_context(headers: &HeaderMap) -> Result<Self, CanonicalError> {
        let token = headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or_default();
        let subject = uuid::Uuid::parse_str(token.trim()).unwrap_or_default();

        Ok(Self {
            ctx: verified_as(subject, "user", &[]),
            authorization: authorization_of(headers),
            request_id: insight_log_context::correlation_id(headers).to_owned(),
        })
    }
}

fn authorization_of(headers: &HeaderMap) -> HeaderMap {
    let mut authorization = HeaderMap::new();
    if let Some(value) = headers.get(AUTHORIZATION) {
        authorization.insert(AUTHORIZATION, value.clone());
    }

    authorization
}

#[cfg(test)]
pub(crate) fn verified_as(
    subject: uuid::Uuid,
    subject_type: &str,
    scopes: &[&str],
) -> SecurityContext {
    SecurityContext::builder()
        .subject_id(subject)
        .subject_type(subject_type)
        .subject_tenant_id(Authenticated::TEST_TENANT)
        .token_scopes(scopes.iter().map(|scope| (*scope).to_owned()).collect())
        .build()
        .unwrap_or_else(|error| panic!("the test context builds: {error}"))
}

#[cfg(test)]
pub(crate) const TEST_SUBJECT: uuid::Uuid =
    uuid::Uuid::from_u128(0x7e57_0000_0000_4000_8000_0000_0000_0002);

#[cfg(test)]
pub(crate) const TEST_BEARER: &str = "Bearer 7e570000-0000-4000-8000-000000000002";

#[cfg(test)]
pub(crate) fn verified(subject_type: &str, scopes: &[&str]) -> SecurityContext {
    verified_as(TEST_SUBJECT, subject_type, scopes)
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "axum's extractor trait is async; the context is already in the request"
)]
impl<S: Send + Sync> FromRequestParts<S> for Authenticated {
    type Rejection = CanonicalError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Self::from_parts(&parts.extensions, &parts.headers)
    }
}

fn unauthenticated() -> CanonicalError {
    CanonicalError::unauthenticated()
        .with_reason("BEARER_REQUIRED")
        .create()
}

pub(crate) async fn caller(
    state: &AppState,
    auth: &Authenticated,
    denied: fn() -> CanonicalError,
) -> Result<Caller, CanonicalError> {
    if !state.identity.is_configured() {
        tracing::error!("identity service is not configured; the caller cannot be verified");
        return Err(CanonicalError::internal("failed to verify caller permissions").create());
    }
    // SAFETY: tenant data is keyed by the token's tenant; a context without one is refused.
    let Some(tenant) = TenantId::new(auth.context().subject_tenant_id()) else {
        tracing::warn!("the caller's token names no tenant");
        return Err(denied());
    };

    let bearer = auth.bearer()?;
    let caller = state
        .identity
        .caller(&bearer, tenant)
        .await
        .map_err(|error| {
            if error.is_about_the_caller() {
                tracing::warn!(error = %error, "the caller could not be identified");
                return denied();
            }
            tracing::error!(error = %error, "the caller's role could not be read");
            CanonicalError::internal("failed to verify caller permissions").create()
        })?;
    let caller = caller.ok_or_else(denied)?;

    if caller.person.uuid() != auth.context().subject_id() {
        tracing::warn!("identity named another person than the verified token");
        return Err(denied());
    }

    Ok(caller)
}

pub(crate) async fn require_admin(
    state: &AppState,
    auth: &Authenticated,
    denied: fn() -> CanonicalError,
) -> Result<Caller, CanonicalError> {
    let caller = caller(state, auth, denied).await?;
    if caller.is_administrator() {
        return Ok(caller);
    }

    Err(denied())
}

#[derive(Debug)]
pub(crate) struct AppState {
    metrics: Warehouse,
    definitions: Arc<dyn Tenants<dyn DefinitionStore>>,
    chat: ChatClient,
    identity: IdentityClient,
    datasets: Datasets,
    catalog: Catalog,
    drilldown_slots: Arc<tokio::sync::Semaphore>,
    preview_slots: Arc<tokio::sync::Semaphore>,
    widget_run_slots: Arc<tokio::sync::Semaphore>,
    scoring_slots: Arc<tokio::sync::Semaphore>,
    alerts: Option<Alerts>,
    record_links: RecordLinks,
    scoring: Arc<dyn Tenants<dyn crate::v3::store::scoring::ScoringStore>>,
    host: crate::v3::host::Host,
    audit: insight_audit::Emitter,
    scoring_service: Option<Arc<scoring::ScoringService>>,
    preset_scores: std::sync::Mutex<Option<crate::v3::domain::scoring::PresetReadings>>,
    scoring_today: std::sync::Mutex<Option<chrono::NaiveDate>>,
    scoring_window_days: u32,
    #[cfg(test)]
    test_bearer: std::sync::Mutex<Option<&'static str>>,
}

#[derive(Debug)]
pub(crate) struct Alerts {
    pub(crate) store: Arc<dyn Tenants<dyn AlertStore>>,
    pub(crate) tenants: Arc<dyn crate::v3::domain::alerts::rule::AlertTenants>,
    pub(crate) schedule: Arc<dyn AlertSchedule>,
    pub(crate) deliveries: Arc<dyn Deliveries>,
    pub(crate) providers: std::collections::BTreeMap<String, Arc<dyn Provider>>,
    pub(crate) limits: Limits,
    pub(crate) destinations: Destinations,
}

#[derive(Debug, Clone)]
pub(crate) struct Datasets {
    pub(crate) rows: Arc<dyn Tenants<dyn crate::v3::domain::datasets::Datasets>>,
    pub(crate) tables: Arc<DatasetTables>,
    pub(crate) database: String,
    pub(crate) preview_rows: u64,
}

const DEFAULT_PREVIEW_ROWS: u64 = 50;

impl Datasets {
    pub(crate) fn new(
        rows: Arc<dyn Tenants<dyn crate::v3::domain::datasets::Datasets>>,
        tables: DatasetTables,
        database: String,
        preview_rows: u64,
    ) -> Self {
        Self {
            rows,
            tables: Arc::new(tables),
            database,
            preview_rows,
        }
    }

    #[cfg(test)]
    pub(crate) fn holding(url: &str, declared: &[(&str, serde_json::Value)]) -> Self {
        Self::holding_in(url, &[crate::v3::domain::access::TenantId::TEST], declared)
    }

    #[cfg(test)]
    pub(crate) fn holding_in(
        url: &str,
        tenants: &[crate::v3::domain::access::TenantId],
        declared: &[(&str, serde_json::Value)],
    ) -> Self {
        use crate::v3::domain::datasets::{Datasets as _, Finish};

        let all = crate::v3::store::datasets::memory::MemoryDatasets::at(chrono::Utc::now());

        futures::executor::block_on(async {
            for (tenant, (named, declaration)) in tenants
                .iter()
                .flat_map(|tenant| declared.iter().map(move |entry| (*tenant, entry)))
            {
                let rows = all.scoped(tenant);
                let name = crate::v3::domain::definition::DefinitionId::parse(named)
                    .unwrap_or_else(|error| panic!("`{named}` should be a dataset name: {error}"));
                let attempt = rows
                    .take_create(&name, declaration)
                    .await
                    .unwrap_or_else(|error| panic!("the dataset is claimed: {error}"))
                    .attempt();
                for written in [Finish::Provisioned(format!("ds_{named}_1")), Finish::Ready] {
                    rows.finish(&name, &attempt.token, written)
                        .await
                        .unwrap_or_else(|error| panic!("the dataset is published: {error}"));
                }
            }
        });

        Self::new(
            Arc::new(all),
            DatasetTables::new(insight_clickhouse::Client::new(
                insight_clickhouse::Config::new(url, "insight_datasets"),
            )),
            "insight_datasets".to_owned(),
            DEFAULT_PREVIEW_ROWS,
        )
    }

    pub(crate) fn offline(url: &str) -> Self {
        Self::new(
            Arc::new(crate::v3::store::ByTenant(|tenant| {
                Arc::new(crate::v3::store::datasets::MariaDatasets::new(
                    sea_orm::DatabaseConnection::default(),
                    crate::v3::domain::datasets::Lease::default(),
                    tenant,
                )) as Arc<dyn crate::v3::domain::datasets::Datasets>
            })),
            DatasetTables::new(insight_clickhouse::Client::new(
                insight_clickhouse::Config::new(url, "insight_datasets"),
            )),
            "insight_datasets".to_owned(),
            DEFAULT_PREVIEW_ROWS,
        )
    }
}

impl AppState {
    pub(crate) fn new(
        metrics: Warehouse,
        definitions: Arc<dyn Tenants<dyn DefinitionStore>>,
        chat: ChatClient,
        identity: IdentityClient,
        datasets: Datasets,
        catalog: Catalog,
    ) -> Self {
        Self {
            metrics,
            definitions,
            chat,
            identity,
            datasets,
            catalog,
            drilldown_slots: Arc::new(tokio::sync::Semaphore::new(
                metric_drilldown::MAX_CONCURRENT_PAGES,
            )),
            preview_slots: Arc::new(tokio::sync::Semaphore::new(alerts::MAX_CONCURRENT_PREVIEWS)),
            widget_run_slots: Arc::new(tokio::sync::Semaphore::new(
                dashboard_widgets::MAX_CONCURRENT_WIDGET_RUNS,
            )),
            scoring_slots: Arc::new(tokio::sync::Semaphore::new(scoring::MAX_CONCURRENT_RUNS)),
            alerts: None,
            record_links: RecordLinks::default(),
            scoring: Arc::new(crate::v3::store::scoring::MemoryScoringTenants::default()),
            host: crate::v3::host::Host::default(),
            audit: insight_audit::Emitter::disabled(audit::SERVICE),
            scoring_service: None,
            preset_scores: std::sync::Mutex::new(None),
            scoring_today: std::sync::Mutex::new(None),
            scoring_window_days: crate::v3::domain::scoring::DEFAULT_WINDOW_DAYS,
            #[cfg(test)]
            test_bearer: std::sync::Mutex::new(None),
        }
    }

    pub(crate) fn with_scoring(
        mut self,
        scoring: Arc<dyn Tenants<dyn crate::v3::store::scoring::ScoringStore>>,
    ) -> Self {
        self.scoring = scoring;
        self
    }

    /// The stores as `tenant` sees them: every read and write of the view
    /// keeps to that tenant's rows.
    pub(crate) fn of(&self, tenant: TenantId) -> TenantState<'_> {
        TenantState {
            state: self,
            tenant,
            stores: self.stores(tenant),
        }
    }

    pub(crate) fn stores(&self, tenant: TenantId) -> TenantStores {
        TenantStores {
            definitions: self.definitions.of(tenant),
            datasets: self.datasets.rows.of(tenant),
            scoring: self.scoring.of(tenant),
            alerts: self.alerts.as_ref().map(|alerts| alerts.store.of(tenant)),
            metrics: Arc::new(self.metrics.of(tenant)),
        }
    }

    fn metric_runs_with<'a>(
        &'a self,
        stores: &'a TenantStores,
    ) -> crate::v3::domain::metric_run::MetricRuns<'a> {
        crate::v3::domain::metric_run::MetricRuns::new(
            stores.definitions.as_ref(),
            &stores.metrics,
            stores.datasets.as_ref(),
            &self.datasets.database,
        )
    }

    pub(crate) fn alert_deliverer_with<'a>(
        &'a self,
        stores: &'a TenantStores,
    ) -> Option<crate::v3::domain::alerts::delivery::Deliverer<'a>> {
        let alerts = self.alerts.as_ref()?;

        Some(crate::v3::domain::alerts::delivery::Deliverer::new(
            stores.alerts.as_deref()?,
            &alerts.providers,
        ))
    }

    pub(crate) fn alert_evaluator_with<'a>(
        &'a self,
        stores: &'a TenantStores,
    ) -> Option<crate::v3::domain::alerts::evaluation::Evaluator<'a>> {
        self.alerts.as_ref()?;

        Some(crate::v3::domain::alerts::evaluation::Evaluator::new(
            stores.alerts.as_deref()?,
            self.metric_runs_with(stores),
        ))
    }

    pub(crate) fn with_scoring_window_days(mut self, days: u32) -> Self {
        self.scoring_window_days = days;
        self
    }

    pub(crate) fn scoring_window_days(&self) -> u32 {
        self.scoring_window_days
    }

    #[cfg(test)]
    pub(crate) fn with_test_bearer(self, token: &'static str) -> Self {
        *self
            .test_bearer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(token);
        self
    }

    #[cfg(test)]
    pub(crate) fn test_bearer(&self) -> Option<&'static str> {
        *self
            .test_bearer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn with_audit(mut self, audit: insight_audit::Emitter) -> Self {
        self.audit = audit;
        self
    }

    pub(crate) fn audit(&self) -> &insight_audit::Emitter {
        &self.audit
    }

    pub(crate) fn with_host(mut self, host: Arc<toolkit::ClientHub>) -> Self {
        self.host = crate::v3::host::Host::new(host);
        self
    }

    pub(crate) fn with_scoring_service(mut self, service: scoring::ScoringService) -> Self {
        self.scoring_service = Some(Arc::new(service));
        self
    }

    #[cfg(test)]
    pub(crate) fn with_preset_scores(
        self,
        readings: crate::v3::domain::scoring::PresetReadings,
    ) -> Self {
        *self
            .preset_scores
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(readings);
        self
    }

    pub(crate) fn metric_results(&self) -> Option<Arc<dyn crate::v3::host::MetricResults>> {
        self.host.metric_results()
    }

    pub(crate) fn scoring_service(&self) -> Option<&scoring::ScoringService> {
        self.scoring_service.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn with_scoring_today(self, today: chrono::NaiveDate) -> Self {
        *self
            .scoring_today
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(today);
        self
    }

    pub(crate) fn scoring_today(&self) -> chrono::NaiveDate {
        self.scoring_today
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .unwrap_or_else(|| chrono::Utc::now().date_naive())
    }

    pub(crate) fn preset_scores(&self) -> Option<crate::v3::domain::scoring::PresetReadings> {
        self.preset_scores
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn with_alerts(mut self, alerts: Alerts) -> Self {
        self.alerts = Some(alerts);
        self
    }

    pub(crate) fn with_record_links(mut self, links: RecordLinks) -> Self {
        self.record_links = links;
        self
    }

    pub(crate) fn alert_schedule(&self) -> Option<&dyn AlertSchedule> {
        self.alerts.as_ref().map(|alerts| alerts.schedule.as_ref())
    }

    pub(crate) fn alert_deliveries(&self) -> Option<&dyn Deliveries> {
        self.alerts
            .as_ref()
            .map(|alerts| alerts.deliveries.as_ref())
    }

    pub(crate) fn preview_slots(&self) -> &Arc<tokio::sync::Semaphore> {
        &self.preview_slots
    }

    pub(crate) fn drilldown_slots(&self) -> &Arc<tokio::sync::Semaphore> {
        &self.drilldown_slots
    }

    pub(crate) fn widget_run_slots(&self) -> &Arc<tokio::sync::Semaphore> {
        &self.widget_run_slots
    }

    pub(crate) fn scoring_slots(&self) -> &Arc<tokio::sync::Semaphore> {
        &self.scoring_slots
    }

    pub(crate) fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub(crate) fn identity(&self) -> &IdentityClient {
        &self.identity
    }

    pub(crate) fn chat(&self) -> &ChatClient {
        &self.chat
    }
}

#[derive(Debug)]
pub(crate) struct TenantState<'a> {
    state: &'a AppState,
    tenant: TenantId,
    stores: TenantStores,
}

/// One tenant's view of each store.
#[derive(Debug, Clone)]
pub(crate) struct TenantStores {
    definitions: Arc<dyn DefinitionStore>,
    datasets: Arc<dyn crate::v3::domain::datasets::Datasets>,
    scoring: Arc<dyn crate::v3::store::scoring::ScoringStore>,
    alerts: Option<Arc<dyn AlertStore>>,
    metrics: Arc<MetricRunner>,
}

impl TenantState<'_> {
    pub(crate) fn metrics(&self) -> &MetricRunner {
        &self.stores.metrics
    }

    pub(crate) fn scoring(&self) -> &dyn crate::v3::store::scoring::ScoringStore {
        self.stores.scoring.as_ref()
    }

    pub(crate) fn alerts(&self) -> Option<crate::v3::domain::alerts::rules::AlertRules<'_>> {
        let alerts = self.state.alerts.as_ref()?;

        Some(crate::v3::domain::alerts::rules::AlertRules::new(
            self.tenant,
            self.stores.alerts.as_deref()?,
            alerts.schedule.as_ref(),
            self.metric_runs(),
            alerts.limits,
            &alerts.destinations,
        ))
    }

    #[cfg(test)]
    pub(crate) fn alert_evaluator(
        &self,
    ) -> Option<crate::v3::domain::alerts::evaluation::Evaluator<'_>> {
        self.state.alert_evaluator_with(&self.stores)
    }

    #[cfg(test)]
    pub(crate) fn definitions(&self) -> &dyn crate::v3::domain::definition::Definitions {
        self.stores.definitions.as_ref()
    }

    pub(crate) fn folders(&self) -> &dyn Folders {
        self.stores.definitions.as_ref()
    }

    pub(crate) fn tags(&self) -> &dyn Tags {
        self.stores.definitions.as_ref()
    }

    pub(crate) fn pins(&self) -> &dyn Pins {
        self.stores.definitions.as_ref()
    }

    pub(crate) fn store(&self) -> &dyn DefinitionStore {
        self.stores.definitions.as_ref()
    }

    pub(crate) fn surfaces(&self, caller: Caller) -> crate::v3::domain::surfaces::Surfaces<'_> {
        crate::v3::domain::surfaces::Surfaces::new(
            self.stores.definitions.as_ref(),
            self.datasets(),
            &self.state.datasets.database,
            self.stores.metrics.scope(),
            caller,
        )
    }

    pub(crate) fn assistant(&self) -> crate::v3::domain::assistant::Assistant<'_> {
        crate::v3::domain::assistant::Assistant::new(
            self.stores.definitions.as_ref(),
            self.datasets(),
        )
    }

    pub(crate) fn datasets(&self) -> &dyn crate::v3::domain::datasets::Datasets {
        self.stores.datasets.as_ref()
    }

    pub(crate) fn dataset_records(&self) -> crate::v3::domain::dataset_records::DatasetRecords<'_> {
        crate::v3::domain::dataset_records::DatasetRecords::new(
            self.stores.datasets.as_ref(),
            &self.state.datasets.tables,
            self.state.datasets.preview_rows,
        )
    }

    pub(crate) fn dataset_ingest(&self) -> crate::v3::domain::dataset_ingest::DatasetIngest<'_> {
        crate::v3::domain::dataset_ingest::DatasetIngest::new(
            self.stores.datasets.as_ref(),
            &self.state.datasets.tables,
        )
    }

    pub(crate) fn dataset_lifecycle(
        &self,
    ) -> crate::v3::domain::dataset_lifecycle::DatasetLifecycle<'_> {
        crate::v3::domain::dataset_lifecycle::DatasetLifecycle::new(
            self.stores.datasets.as_ref(),
            &self.state.datasets.tables,
            self.stores.definitions.as_ref(),
        )
    }

    pub(crate) fn metric_runs(&self) -> crate::v3::domain::metric_run::MetricRuns<'_> {
        crate::v3::domain::metric_run::MetricRuns::new(
            self.stores.definitions.as_ref(),
            &self.stores.metrics,
            self.stores.datasets.as_ref(),
            &self.state.datasets.database,
        )
    }

    pub(crate) fn personal_metrics(
        &self,
        caller: Caller,
    ) -> crate::v3::domain::personal::values::PersonalMetrics<'_> {
        crate::v3::domain::personal::values::PersonalMetrics::new(
            self.stores.definitions.as_ref(),
            self.metric_runs(),
            caller,
        )
    }

    pub(crate) fn drilldowns(&self) -> crate::v3::domain::drilldown::Drilldowns<'_> {
        crate::v3::domain::drilldown::Drilldowns::new(
            self.metric_runs(),
            &self.stores.metrics,
            &self.state.record_links,
        )
    }
}

fn openapi_info() -> OpenApiInfo {
    OpenApiInfo {
        title: "Insight v3 Core API".to_owned(),
        version: "0.1.0".to_owned(),
        description: Some(
            "Raw-data ingestion under a personal API token, and the \
             metric, widget and dashboard definitions the portal's custom \
             pages read. The API Gateway mounts this service at /api/v3."
                .to_owned(),
        ),
        servers: Vec::new(),
    }
}

/// State with no reachable store: enough to build the route table offline.
pub(crate) fn offline_state() -> anyhow::Result<Arc<AppState>> {
    let offline = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
        "http://clickhouse.invalid",
        "insight",
    ));
    Ok(Arc::new(AppState::new(
        Warehouse::new(
            offline,
            crate::v3::domain::query::metric_query::People::new("identity"),
            "insight_datasets",
        ),
        Arc::new(crate::v3::store::ByTenant(|tenant| {
            Arc::new(crate::v3::store::definitions::MariaDefinitions::new(
                sea_orm::DatabaseConnection::default(),
                tenant,
            )) as Arc<dyn DefinitionStore>
        })),
        ChatClient::keyless(),
        IdentityClient::new("http://identity.invalid")?,
        crate::v3::api::Datasets::offline("http://offline.invalid"),
        Catalog::new(
            insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                "http://clickhouse.invalid",
                "insight",
            )),
            "insight",
            "insight_datasets",
        ),
    )))
}

pub(crate) fn openapi_document() -> anyhow::Result<utoipa::openapi::OpenApi> {
    let state = offline_state()?;
    let openapi = OpenApiRegistryImpl::new();
    let _ = register_routes(Router::new(), &openapi, state, IngestAdmission::new());

    openapi.build_openapi(&openapi_info()).map_err(|error| {
        anyhow::anyhow!("failed to build insight-v3-core OpenAPI document: {error}")
    })
}

/// Register the routes under `prefix` (empty = at the root). A host that runs this gear next to
/// another one nests it, so v3 `/v1/metrics` does not collide with the host's own routes.
pub(crate) fn register_routes_under(
    prefix: &str,
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: Arc<AppState>,
    admission: IngestAdmission,
) -> Router {
    if prefix.is_empty() {
        return register_routes(router, openapi, state, admission);
    }
    let prefixed = PrefixedRegistry {
        inner: openapi,
        prefix,
    };
    router.nest(
        prefix,
        register_routes(Router::new(), &prefixed, state, admission),
    )
}

/// The gateway matches auth on the registered path, so the spec carries the prefix too.
struct PrefixedRegistry<'a> {
    inner: &'a dyn OpenApiRegistry,
    prefix: &'a str,
}

impl OpenApiRegistry for PrefixedRegistry<'_> {
    fn register_operation(&self, spec: &toolkit::api::operation_builder::OperationSpec) {
        let mut spec = spec.clone();
        spec.path = format!("{}{}", self.prefix, spec.path);
        self.inner.register_operation(&spec);
    }

    fn ensure_schema_raw(
        &self,
        name: &str,
        schemas: Vec<(
            String,
            utoipa::openapi::RefOr<utoipa::openapi::schema::Schema>,
        )>,
    ) -> String {
        self.inner.ensure_schema_raw(name, schemas)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self.inner.as_any()
    }
}

pub(crate) fn register_routes(
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: Arc<AppState>,
    admission: IngestAdmission,
) -> Router {
    let api = raw_data::register_routes(Router::new(), openapi, state.clone(), admission);
    let api = definitions::register_routes(api, openapi, &state);
    let api = duplicate::register_routes(api, openapi, &state);
    let api = sharing::register_routes(api, openapi, &state);
    let api = dashboard_widgets::register_routes(api, openapi, &state);
    let api = folders::register_routes(api, openapi, &state);
    let api = tags::register_routes(api, openapi, &state);
    let api = pins::register_routes(api, openapi, &state);
    let api = datasets::register_routes(api, openapi, &state);
    let api = tables::register_routes(api, openapi, &state);
    let api = personal_metrics::register_routes(api, openapi, &state);
    let api = scoring::register_routes(api, openapi, &state);
    let api = metric_run::register_routes(api, openapi, state.clone());
    let api = metric_drilldown::register_routes(api, openapi, state.clone());
    let api = alerts::register_routes(api, openapi, &state);
    // A spent tenant quota answers 429 on every route that reads the warehouse.
    let api = chat::register_routes(api, openapi, state)
        .layer(axum::middleware::map_response(
            insight_http_retry_after::retry_after_header,
        ))
        .layer(insight_http_metrics::ServerMetricsLayer::new(
            "insight-v3-core",
        ))
        .layer(insight_log_context::LogContextLayer::new());

    router.merge(api)
}

#[cfg(test)]
mod authenticated_tests;
#[cfg(test)]
mod log_leak_tests;
#[cfg(test)]
mod openapi_tests;
#[cfg(test)]
mod prefix_tests;
