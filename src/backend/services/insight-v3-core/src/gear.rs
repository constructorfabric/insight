use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use secrecy::ExposeSecret as _;
use toolkit::api::OpenApiRegistry;
use toolkit::{Gear, GearCtx, RestApiCapability};

use crate::store::Tenants;

static HOST: OnceLock<crate::config::Host> = OnceLock::new();

/// Mark this process as a host that runs the gear beside its own. Call it before the config loads.
pub fn run_as_second_gear() {
    let _ = HOST.set(crate::config::Host::SecondGear);
}

fn host() -> crate::config::Host {
    HOST.get()
        .copied()
        .unwrap_or(crate::config::Host::Standalone)
}

#[toolkit::gear(name = "insight-v3-core", capabilities = [rest])]
pub struct InsightV3CoreGear {
    state: OnceLock<GearState>,
}

#[derive(Debug)]
enum GearState {
    Off,
    Running(RuntimeState),
}

impl Default for InsightV3CoreGear {
    fn default() -> Self {
        Self {
            state: OnceLock::new(),
        }
    }
}

impl std::fmt::Debug for InsightV3CoreGear {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InsightV3CoreGear")
            .field("state", &self.state.get())
            .finish()
    }
}

#[derive(Debug)]
struct RuntimeState {
    app: Arc<crate::api::AppState>,
    admission: crate::api::admission::IngestAdmission,
    route_prefix: String,
}

const RECONCILE_EVERY: std::time::Duration = std::time::Duration::from_mins(5);

async fn start_workers(
    config: &crate::config::ValidatedConfig,
    app: &Arc<crate::api::AppState>,
    cancellation: &tokio_util::sync::CancellationToken,
) -> anyhow::Result<()> {
    start_alerts(config.alerts(), app, cancellation.child_token()).await?;
    start_scoring_nightly(config, app, cancellation.child_token()).await
}

fn with_scoring_settings(
    app: crate::api::AppState,
    scoring: &crate::config::ScoringConfig,
    db: sea_orm::DatabaseConnection,
) -> crate::api::AppState {
    let runs_kept = scoring.runs_kept;
    app.with_scoring(Arc::new(crate::store::scoring::MariaScoring::tenants(
        db, runs_kept,
    )))
    .with_scoring_window_days(scoring.window_days)
}

struct ScoringNightly(Arc<crate::api::AppState>);

#[async_trait]
impl crate::store::scoring_schedule::NightlyRun for ScoringNightly {
    async fn run(
        &self,
        tenant: crate::domain::access::TenantId,
    ) -> Result<serde_json::Value, String> {
        crate::api::scoring_nightly::run_nightly(&self.0, tenant, chrono::Utc::now().date_naive())
            .await
            .map_err(|error| format!("{error:?}"))
    }
}

async fn start_scoring_nightly(
    config: &crate::config::ValidatedConfig,
    app: &Arc<crate::api::AppState>,
    cancellation: tokio_util::sync::CancellationToken,
) -> anyhow::Result<()> {
    let nightly = config.scoring_nightly();
    let redis_url = nightly.redis_url.expose_secret();
    if redis_url.is_empty() {
        if nightly.enabled {
            tracing::warn!(
                "the nightly scoring job is off: set scoring_nightly.redis_url, or enable alerts"
            );
        }
        return Ok(());
    }

    let schedule = crate::store::scoring_schedule::NightlySchedule::connect(redis_url).await?;
    if !nightly.enabled || app.scoring_service().is_none() {
        schedule.remove().await?;
        tracing::info!(
            enabled = nightly.enabled,
            credential = app.scoring_service().is_some(),
            "the nightly scoring job is off"
        );
        return Ok(());
    }

    schedule
        .ensure(
            config.scoring_tenants(),
            &nightly.pattern,
            nightly.attempts,
            std::time::Duration::from_secs(nightly.backoff_secs),
        )
        .await?;
    let worker = crate::store::scoring_schedule::NightlyWorker::start(
        redis_url,
        Arc::new(ScoringNightly(Arc::clone(app))),
        std::time::Duration::from_secs(nightly.lock_secs),
    )
    .await?;
    tracing::info!(
        pattern = nightly.pattern.as_str(),
        tenants = config.scoring_tenants().len(),
        "the nightly scoring job is scheduled"
    );

    tokio::spawn(async move {
        cancellation.cancelled().await;
        worker.stop().await;
        tracing::info!("nightly scoring worker stopped");
    });

    Ok(())
}

async fn start_alerts(
    config: &crate::config::AlertsConfig,
    app: &Arc<crate::api::AppState>,
    cancellation: tokio_util::sync::CancellationToken,
) -> anyhow::Result<()> {
    if app.alert_schedule().is_none() || app.alert_deliveries().is_none() {
        return Ok(());
    }

    crate::api::alert_jobs::repair(app).await;

    let jobs = Arc::new(crate::api::alert_jobs::AlertJobs(Arc::clone(app)));
    let worker = crate::store::alert_schedule::AlertWorker::start(
        config.redis_url.expose_secret(),
        jobs.clone(),
        config.evaluation_concurrency,
        std::time::Duration::from_secs(config.evaluation_lock_secs),
    )
    .await?;
    tracing::info!(
        concurrency = config.evaluation_concurrency,
        "alert worker started"
    );

    let delivery_worker = crate::store::alert_schedule::DeliveryWorker::start(
        config.redis_url.expose_secret(),
        jobs,
        config.delivery_concurrency,
        std::time::Duration::from_secs(config.delivery_timeout_secs),
        config.delivery_attempts,
    )
    .await?;
    tracing::info!(
        concurrency = config.delivery_concurrency,
        "delivery worker started"
    );

    let repairing = Arc::clone(app);
    let stop = cancellation.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(RECONCILE_EVERY);
        every.tick().await;
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                _ = every.tick() => crate::api::alert_jobs::repair(&repairing).await,
            }
        }
    });

    tokio::spawn(async move {
        cancellation.cancelled().await;
        worker.stop().await;
        delivery_worker.stop().await;
        tracing::info!("alert workers stopped");
    });

    Ok(())
}

fn definitions_of(
    db: sea_orm::DatabaseConnection,
) -> Arc<dyn Tenants<dyn crate::domain::folders::DefinitionStore>> {
    Arc::new(crate::store::ByTenant(move |tenant| {
        Arc::new(crate::store::definitions::MariaDefinitions::new(
            db.clone(),
            tenant,
        )) as Arc<dyn crate::domain::folders::DefinitionStore>
    }))
}

fn datasets_of(
    db: sea_orm::DatabaseConnection,
    lease: crate::domain::datasets::Lease,
) -> Arc<dyn Tenants<dyn crate::domain::datasets::Datasets>> {
    Arc::new(crate::store::ByTenant(move |tenant| {
        Arc::new(crate::store::datasets::MariaDatasets::new(
            db.clone(),
            lease,
            tenant,
        )) as Arc<dyn crate::domain::datasets::Datasets>
    }))
}

fn alerts_of(
    db: sea_orm::DatabaseConnection,
    kept_per_rule: u64,
) -> Arc<dyn Tenants<dyn crate::domain::alerts::rule::AlertStore>> {
    Arc::new(crate::store::ByTenant(move |tenant| {
        Arc::new(crate::store::alerts::MariaAlerts::new(
            db.clone(),
            kept_per_rule,
            tenant,
        )) as Arc<dyn crate::domain::alerts::rule::AlertStore>
    }))
}

#[async_trait]
impl Gear for InsightV3CoreGear {
    async fn init(&self, ctx: &GearCtx) -> anyhow::Result<()> {
        let Some(config) = self.enabled_config(ctx)? else {
            return Ok(());
        };
        let db = sea_orm::Database::connect(config.database_url().expose_secret()).await?;
        let db_for_alerts = db.clone();
        let db_for_scoring = db.clone();
        let definitions = definitions_of(db.clone());
        let datasets = crate::api::Datasets::new(
            datasets_of(db, config.dataset_lease()),
            crate::store::dataset_tables::DatasetTables::new(config.datasets_client()),
            config.datasets_database(),
            config.dataset_preview_rows(),
        );
        let admission = crate::api::admission::IngestAdmission::new();
        let chat = crate::chat::ChatClient::new(config.anthropic_token(), config.chat_model());
        let mut app = crate::api::AppState::new(
            crate::domain::query::metric_query::Warehouse::new(
                config.clickhouse_query_client(),
                crate::domain::query::metric_query::People::new(config.identity_database()),
                config.datasets_database(),
            ),
            definitions,
            chat,
            crate::store::identity::IdentityClient::new(config.identity_url())?,
            datasets,
            crate::store::catalog::Catalog::new(
                config.clickhouse_query_client(),
                config.clickhouse_database(),
                &config.datasets_database(),
            ),
        );
        if config.alerts().enabled {
            let alerts = config.alerts();
            app = app.with_alerts(crate::api::Alerts {
                store: alerts_of(db_for_alerts.clone(), alerts.notifications_kept_per_rule),
                tenants: Arc::new(crate::store::alerts::MariaAlertTenants::new(db_for_alerts)),
                schedule: Arc::new(
                    crate::store::alert_schedule::RedisSchedule::connect(
                        alerts.redis_url.expose_secret(),
                    )
                    .await?,
                ),
                deliveries: Arc::new(
                    crate::store::alert_schedule::RedisDeliveries::connect(
                        alerts.redis_url.expose_secret(),
                        alerts.delivery_attempts,
                        std::time::Duration::from_secs(alerts.delivery_backoff_secs),
                    )
                    .await?,
                ),
                providers: crate::store::providers::providers(
                    &alerts.destinations,
                    std::time::Duration::from_secs(alerts.delivery_timeout_secs),
                )?,
                limits: alerts.limits(),
                destinations: alerts.destinations(),
            });
        }
        let mut app = with_scoring_settings(app, config.scoring(), db_for_scoring);
        if !config.analytics_url().is_empty() {
            app = app.with_analytics_url(config.analytics_url().to_owned());
        }
        if let Some(credential) = config.service_credential() {
            let service = crate::api::scoring::ScoringService::open(
                credential.name,
                std::path::Path::new(credential.key_path),
                credential.endpoint,
            )
            .map_err(|error| anyhow::anyhow!("scoring service credential: {error}"))?;
            app = app.with_scoring_service(service);
        }
        let app = Arc::new(
            app.with_record_links(crate::domain::record_link::RecordLinks::new(
                config.external_sources().clone(),
                config.clickhouse_database(),
            )),
        );
        let runtime = RuntimeState {
            app: Arc::clone(&app),
            admission,
            route_prefix: config.route_prefix().to_owned(),
        };
        self.state
            .set(GearState::Running(runtime))
            .map_err(|_| anyhow::anyhow!("{} gear already initialized", Self::MODULE_NAME))?;

        if config.mcp().enabled {
            let Some(tenant) = config.install_tenant() else {
                anyhow::bail!("MCP needs gears.insight-v3-core.config.tenant_id");
            };
            crate::mcp::start(
                config.mcp(),
                crate::mcp::tools::CustomSurfaces::new(Arc::clone(&app), tenant),
                ctx.cancellation_token().child_token(),
            )
            .await?;
        }

        start_workers(&config, &app, ctx.cancellation_token()).await?;

        Ok(())
    }
}

impl InsightV3CoreGear {
    fn enabled_config(
        &self,
        ctx: &GearCtx,
    ) -> anyhow::Result<Option<crate::config::ValidatedConfig>> {
        let section = match ctx.config::<serde_json::Value>() {
            Ok(section) => Some(section),
            Err(
                toolkit::ConfigError::GearNotFound { .. }
                | toolkit::ConfigError::MissingConfigSection { .. },
            ) => None,
            Err(error) => return Err(error.into()),
        };
        match crate::config::GearConfig::decide(section.as_ref(), host())? {
            crate::config::Decision::On(config) => Ok(Some((*config).validate()?)),
            crate::config::Decision::Off => {
                tracing::info!("the insight-v3-core gear is off");
                self.state.set(GearState::Off).map_err(|_| {
                    anyhow::anyhow!("{} gear already initialized", Self::MODULE_NAME)
                })?;
                Ok(None)
            }
        }
    }
}

impl RestApiCapability for InsightV3CoreGear {
    fn register_rest(
        &self,
        _ctx: &GearCtx,
        router: axum::Router,
        openapi: &dyn OpenApiRegistry,
    ) -> anyhow::Result<axum::Router> {
        let state = self
            .state
            .get()
            .ok_or_else(|| anyhow::anyhow!("insight-v3-core gear not initialized"))?;
        let runtime = match state {
            GearState::Off => return Ok(router),
            GearState::Running(runtime) => runtime,
        };

        Ok(crate::api::register_routes_under(
            &runtime.route_prefix,
            router,
            openapi,
            runtime.app.clone(),
            runtime.admission.clone(),
        ))
    }
}

/// Run the migrations of the gear; a gear that is off has none to run.
///
/// # Errors
/// Returns an error when the config is invalid or a migration fails.
pub async fn run_migrate(app: &toolkit::bootstrap::AppConfig) -> anyhow::Result<()> {
    match crate::config::GearConfig::decide(crate::config::GearConfig::section(app), host())? {
        crate::config::Decision::On(config) => migrate((*config).validate_stores()?).await,
        crate::config::Decision::Off => {
            tracing::info!("the insight-v3-core gear is off. Its migrations did not run");
            Ok(())
        }
    }
}

/// Validate the config of the gear; a gear that is off passes.
///
/// # Errors
/// Returns an error when the config is invalid.
pub fn check_config(app: &toolkit::bootstrap::AppConfig) -> anyhow::Result<()> {
    match crate::config::GearConfig::decide(crate::config::GearConfig::section(app), host())? {
        crate::config::Decision::On(config) => {
            (*config).validate()?;
            Ok(())
        }
        crate::config::Decision::Off => Ok(()),
    }
}

async fn migrate(config: crate::config::StoreConfig) -> anyhow::Result<()> {
    let healed = crate::migration::migrate(
        config.clickhouse(),
        config.datasets_database(),
        config.install_tenant(),
    )
    .await?;
    tracing::info!(
        rebuilt = healed.rebuilt.len(),
        restamped = healed.restamped.len(),
        windowed = healed.windowed.len(),
        "datasets database migration complete"
    );

    let db = sea_orm::Database::connect(config.database_url().expose_secret()).await?;
    crate::store::definitions::migration::migrate(&db, config.install_tenant()).await?;
    tracing::info!("definitions migration complete");

    Ok(())
}
