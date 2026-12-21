use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use secrecy::ExposeSecret;
use toolkit::api::OpenApiRegistry;
use toolkit::{Gear, GearCtx, RestApiCapability, RunnableCapability};

use crate::config::{GearConfig, extract_gear_config};
use crate::domain::connector_catalog::{self, ConnectorCatalog};
use crate::infra::connector_secrets::KubernetesStore;
use crate::{api, infra};

#[derive(Debug, Default)]
#[toolkit::gear(name = "connectors", capabilities = [rest, stateful])]
pub(crate) struct ConnectorsGear {
    state: OnceLock<Arc<api::AppState>>,
    catalog: OnceLock<Arc<ConnectorCatalog>>,
    store: OnceLock<api::Store>,
}

#[async_trait]
impl Gear for ConnectorsGear {
    async fn init(&self, ctx: &GearCtx) -> anyhow::Result<()> {
        let config: GearConfig = ctx.config()?;
        config.validate()?;
        let catalog = connector_catalog::load(config.show_mock_connector)?;
        let database_url = config.database_url()?;
        let db = infra::db::connect(database_url.expose_secret()).await?;
        infra::db::assert_schema_compatible(&db).await?;

        let mut ch_config =
            insight_clickhouse::Config::new(&config.clickhouse_url, &config.clickhouse_database)
                .with_query_bounds(config.clickhouse_query);
        if !config.clickhouse_user.is_empty() {
            ch_config = ch_config.with_auth(
                &config.clickhouse_user,
                config.clickhouse_password.expose_secret(),
            );
        }
        let mut cluster = if config.cluster.enabled {
            crate::infra::cluster::Cluster::new(
                kube::Client::try_default().await?,
                &config.namespace,
            )
        } else {
            crate::infra::cluster::Cluster::disabled()
        }
        .with_reconcile_workflow(config.reconcile_workflow_name);
        cluster.query_log_replicas = config.query_log_cluster;
        cluster.history_runs_per_instance = config.history_runs_per_instance;
        cluster.airbyte_namespace = config.airbyte_namespace;
        cluster.airbyte_placement = config.airbyte_placement;
        cluster.airbyte_reader = config.airbyte_reader;
        cluster.suspended_tenants =
            std::sync::Arc::new(config.suspended_tenants.into_iter().collect());
        let store: api::Store = match &cluster.client {
            Some(client) if !config.connector_secrets_namespace.is_empty() => Some(Arc::new(
                KubernetesStore::new(client.clone(), &config.connector_secrets_namespace),
            )),
            _ => None,
        };
        let audit = insight_audit::Emitter::start(api::AUDIT_SERVICE, &config.audit)?;
        let state = api::AppState {
            audit,
            cluster,
            schedule_slots: tokio::sync::Semaphore::new(4),
            status_slots: tokio::sync::Semaphore::new(4),
            schedule_db_timeout: crate::domain::connector_schedules::DB_TIMEOUT,
            ingestion_read_slots: tokio::sync::Semaphore::new(api::MAX_CONCURRENT_READS),
            db,
            ch: insight_clickhouse::Client::new(ch_config),
            identity: infra::identity::IdentityClient::new(&config.identity_url)?,
        };
        self.state
            .set(Arc::new(state))
            .map_err(|_| anyhow::anyhow!("connectors gear already initialized"))?;
        self.catalog
            .set(Arc::new(catalog))
            .map_err(|_| anyhow::anyhow!("connectors gear already initialized"))?;
        self.store
            .set(store)
            .map_err(|_| anyhow::anyhow!("connectors gear already initialized"))?;
        tracing::info!("starting connectors gear");
        Ok(())
    }
}

impl RestApiCapability for ConnectorsGear {
    fn register_rest(
        &self,
        _ctx: &GearCtx,
        router: axum::Router,
        openapi: &dyn OpenApiRegistry,
    ) -> anyhow::Result<axum::Router> {
        let (Some(state), Some(catalog), Some(store)) =
            (self.state.get(), self.catalog.get(), self.store.get())
        else {
            anyhow::bail!("connectors gear not initialized");
        };
        Ok(api::register_routes(
            router,
            openapi,
            Arc::clone(state),
            Arc::clone(catalog),
            store.clone(),
        ))
    }
}

#[async_trait]
impl RunnableCapability for ConnectorsGear {
    async fn start(&self, cancel: tokio_util::sync::CancellationToken) -> anyhow::Result<()> {
        let state = self
            .state
            .get()
            .ok_or_else(|| anyhow::anyhow!("connectors has not initialized"))?
            .clone();
        if state.cluster.client.is_some() {
            tokio::spawn(crate::domain::run_history::observer::run(state, cancel));
        }
        Ok(())
    }
    async fn stop(
        &self,
        _deadline_token: tokio_util::sync::CancellationToken,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

pub(crate) async fn run_migrate(app: &toolkit::bootstrap::AppConfig) -> anyhow::Result<()> {
    let config = extract_gear_config(app)?;
    let database_url = config.database_url()?;
    let install_tenant = match config.tenant_id.as_str() {
        "" => None,
        raw => Some(
            uuid::Uuid::parse_str(raw)
                .map_err(|_| anyhow::anyhow!("gears.connectors.config.tenant_id must be a UUID"))?,
        ),
    }
    .filter(|tenant| !tenant.is_nil());
    insight_migration::with_migration_session(
        database_url.expose_secret(),
        infra::db::MIGRATION_LOCK,
        infra::db::MIGRATION_LOCK_TIMEOUT,
        |db| async move {
            use sea_orm_migration::MigratorTrait;

            use crate::migration::m20261211_000001_connector_tenant::{
                claim_unowned, report_unowned,
            };

            crate::migration::Migrator::up(&db, None).await?;
            match install_tenant {
                Some(tenant) => claim_unowned(&db, tenant).await?,
                None => report_unowned(&db).await?,
            }
            Ok(())
        },
    )
    .await?;
    tracing::info!("migrations complete");
    Ok(())
}

pub(crate) fn check_config(app: &toolkit::bootstrap::AppConfig) -> anyhow::Result<()> {
    extract_gear_config(app)?.validate()
}
