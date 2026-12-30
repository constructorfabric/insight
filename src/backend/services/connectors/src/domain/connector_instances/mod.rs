pub(crate) mod dto;
mod fields;
mod model;
mod network;
mod reconcile_run;
mod rows;
pub(crate) mod store;

use chrono::Utc;
use futures_util::{FutureExt, TryFutureExt};
use insight_clickhouse::Scoped;
use kube::api::DynamicObject;
use sea_orm::DatabaseConnection;
use tokio::sync::Semaphore;

use crate::domain::connector_catalog::{CatalogEntry, ConnectorCatalog};
use crate::domain::connector_health::{
    ConnectorSummary, RunResult, read_configured, read_finished, read_health, read_results,
};
use crate::domain::connector_schedules::validation::Violation;
use crate::domain::connector_schedules::{self, Instance, Pauses, Tenant};
use crate::domain::connector_status::Decision;
use crate::infra::cluster::{self, Cluster};
use dto::{ConnectorInstance, CreateRequest, PatchRequest};
pub(crate) use fields::{Fields, SecretData, StoredData};
use model::generate_source_id;
pub(crate) use model::{DisplayName, ManagedBy, Revision};
use reconcile_run::{CONNECTOR_LABEL, TENANT_LABEL};
pub(crate) use rows::InstanceStatus;
use store::{ConnectorStore, StoreError, Stored, Write};

const INSTANCE_LIMIT: usize = 20;
const DISPLAY_NAME: &str = "Enter a name of 1 to 100 characters.";
const UNKNOWN_CONNECTOR: &str = "Choose a connector from the catalog.";
const OPERATOR_ONLY: &str = "Only an operator can add this connector.";

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("The connector was not found.")]
    NotFound,
    #[error("The request has fields with problems.")]
    Invalid(Vec<Violation>),
    #[error(transparent)]
    Conflict(#[from] Conflict),
    #[error("The connector changed. Reload the page and try again.")]
    Stale,
    #[error("Connectors cannot be managed here. Ask your operator.")]
    Unavailable,
    #[error("Insight is busy. Try again.")]
    Busy,
    #[error(transparent)]
    Store(StoreError),
    #[error(transparent)]
    StoreRefused(StoreError),
    #[error(transparent)]
    Ledger(#[from] insight_clickhouse::Error),
    #[error(transparent)]
    Pauses(#[from] connector_schedules::Error),
}

#[derive(Debug, Clone, Copy, thiserror::Error)]
pub(crate) enum Conflict {
    #[error("Another connector already uses this ID. Try again.")]
    SourceIdInUse,
    #[error("Another connector of this type uses this name.")]
    DisplayNameInUse,
    #[error("You cannot add more connectors. Remove one first.")]
    Limit,
    #[error("Your operator manages this connector. Only your operator can change or remove it.")]
    ReadOnly,
}

impl Conflict {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::SourceIdInUse => "SOURCE_ID_IN_USE",
            Self::DisplayNameInUse => "DISPLAY_NAME_IN_USE",
            Self::Limit => "INSTANCE_LIMIT",
            Self::ReadOnly => "READ_ONLY",
        }
    }
}

#[derive(Debug)]
pub(crate) enum Update {
    Written(ConnectorInstance),
    Unchanged(ConnectorInstance),
}

#[derive(Debug)]
pub(crate) struct Caller<'a> {
    pub(crate) tenant: Tenant,
    pub(crate) person: String,
    pub(crate) store: Option<&'a dyn ConnectorStore>,
    pub(crate) catalog: &'a ConnectorCatalog,
    pub(crate) ledger: Scoped<'a>,
    pub(crate) db: &'a DatabaseConnection,
    pub(crate) cluster: &'a Cluster,
    pub(crate) slots: &'a Semaphore,
    pub(crate) status_slots: &'a Semaphore,
}

impl From<StoreError> for Error {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::NameInUse => Self::Conflict(Conflict::SourceIdInUse),
            StoreError::Stale => Self::Stale,
            StoreError::NotFound => Self::NotFound,
            StoreError::Unavailable(_) => Self::Store(error),
            StoreError::Refused(_) => Self::StoreRefused(error),
        }
    }
}

pub(crate) async fn list(caller: &Caller<'_>) -> Result<Vec<ConnectorInstance>, Error> {
    let store = caller.store.ok_or(Error::Unavailable)?;
    let (signals, health) = tokio::try_join!(
        tenant_signals(caller, store.list(caller.tenant).map_err(Error::from)),
        read_health(caller.ledger).map_err(Error::from),
    )?;
    rows_of(caller, signals, &health.summaries, rows::rows).await
}

pub(crate) async fn statuses(
    caller: &Caller<'_>,
    health: &[ConnectorSummary],
) -> Result<Vec<InstanceStatus>, Error> {
    let stored = async {
        match caller.store {
            Some(store) => store.list(caller.tenant).await.map_err(Error::from),
            None => Ok(Vec::new()),
        }
    };
    let signals = tenant_signals(caller, stored).await?;
    rows_of(caller, signals, health, rows::statuses).await
}

pub(crate) async fn status(
    caller: &Caller<'_>,
    instance: &Instance,
) -> Result<Option<Decision>, Error> {
    // INVARIANT: the permit lives through the reads; status reads have their own cap, apart from writes.
    let _slot = connector_schedules::slot(caller.status_slots)
        .await
        .map_err(|_| Error::Busy)?;
    let statuses = one(caller, instance, None, rows::statuses).await?;
    Ok(statuses
        .into_iter()
        .find(|row| instance.matches(&row.connector, &row.source_id))
        .map(|row| row.decision))
}

async fn one<T>(
    caller: &Caller<'_>,
    instance: &Instance,
    known: Option<Vec<Stored>>,
    build: impl FnOnce(&ConnectorCatalog, Tenant, Vec<Stored>, &rows::Facts<'_>) -> T,
) -> Result<T, Error> {
    let main = rows::main_instance(caller.catalog, instance);
    let members = rows::members(caller.catalog, &main);
    let keys: Vec<(&str, &str)> = members
        .iter()
        .map(|member| (member.connector(), member.source_id()))
        .collect();
    let (signals, health) = tokio::try_join!(
        instance_signals(caller, instance, &main, &members, known),
        read_configured(caller.ledger, &keys).map_err(Error::from),
    )?;
    rows_of(caller, signals, &health, build).await
}

#[derive(Debug)]
struct Signals {
    stored: Vec<Stored>,
    results: Vec<RunResult>,
    runs: Vec<Instance>,
    cron_workflows: Vec<DynamicObject>,
    pauses: Pauses,
}

async fn tenant_signals(
    caller: &Caller<'_>,
    stored: impl Future<Output = Result<Vec<Stored>, Error>>,
) -> Result<Signals, Error> {
    let stored = stored.await?;
    let results = results_of(caller, &stored).await?;
    let jobs = format!("{TENANT_LABEL}={}", caller.tenant);
    let (runs, cron_workflows, pauses) = tokio::try_join!(
        reconcile_runs(caller, None).map(Ok),
        sync_cron_workflows(caller, &jobs).map(Ok),
        connector_schedules::pauses(caller.db, caller.cluster, caller.tenant).map_err(Error::from),
    )?;
    Ok(Signals {
        stored,
        results,
        runs,
        cron_workflows,
        pauses,
    })
}

async fn instance_signals(
    caller: &Caller<'_>,
    instance: &Instance,
    main: &Instance,
    members: &[Instance],
    known: Option<Vec<Stored>>,
) -> Result<Signals, Error> {
    let mut stored: Vec<Stored> = match (known, caller.store) {
        (Some(known), _) => known,
        (None, Some(store)) => {
            let mut found = store.get(caller.tenant, main).await?;
            if found.is_none() && !instance.matches(main.connector(), main.source_id()) {
                found = store.get(caller.tenant, instance).await?;
            }
            found.into_iter().collect()
        }
        (None, None) => Vec::new(),
    };
    let results = results_of(caller, &stored).await?;
    if let Some(store) = caller.store {
        for part in rows::parts_without_a_pass(caller.tenant, main, members, &stored, &results) {
            stored.extend(store.get(caller.tenant, part).await?);
        }
    }

    let names: Vec<&str> = members.iter().map(Instance::connector).collect();
    let jobs = format!(
        "{TENANT_LABEL}={},{CONNECTOR_LABEL} in ({})",
        caller.tenant,
        names.join(",")
    );
    let (runs, cron_workflows, pauses) = tokio::try_join!(
        reconcile_runs(caller, Some(main)).map(Ok),
        sync_cron_workflows(caller, &jobs).map(Ok),
        connector_schedules::instance_pauses(caller.db, caller.cluster, caller.tenant, members)
            .map_err(Error::from),
    )?;
    Ok(Signals {
        stored,
        results,
        runs,
        cron_workflows,
        pauses,
    })
}

// INVARIANT: the results are read before the sync jobs. Reconcile removes the revision label before it records a
// failure, so a new failure never meets its old label.
async fn results_of(caller: &Caller<'_>, stored: &[Stored]) -> Result<Vec<RunResult>, Error> {
    let revisions: Vec<&str> = stored
        .iter()
        .map(|stored| stored.revision.as_str())
        .collect();
    Ok(read_results(caller.ledger, &revisions).await?)
}

async fn rows_of<T>(
    caller: &Caller<'_>,
    signals: Signals,
    health: &[ConnectorSummary],
    build: impl FnOnce(&ConnectorCatalog, Tenant, Vec<Stored>, &rows::Facts<'_>) -> T,
) -> Result<T, Error> {
    let Signals {
        stored,
        results,
        runs,
        cron_workflows,
        pauses,
    } = signals;
    let parts = rows::sync_parts(
        caller.catalog,
        caller.tenant,
        &stored,
        health,
        &runs,
        &cron_workflows,
    );
    let finished = read_finished(caller.ledger, &parts).await?;
    let facts = rows::Facts {
        health,
        finished: &finished,
        results: &results,
        pauses: &pauses,
        runs: &runs,
        cron_workflows: &cron_workflows,
        now: Utc::now(),
    };
    Ok(build(caller.catalog, caller.tenant, stored, &facts))
}

async fn reconcile_runs(caller: &Caller<'_>, of: Option<&Instance>) -> Vec<Instance> {
    let listed = reconcile_run::instances_with_runs(caller.cluster, caller.tenant, of).await;
    or_no_signal(listed, "Workflow", caller.tenant)
}

async fn sync_cron_workflows(caller: &Caller<'_>, labels: &str) -> Vec<DynamicObject> {
    match caller.cluster.list_sync_jobs(labels).await {
        Err(cluster::Error::Disabled) => Vec::new(),
        listed => or_no_signal(listed, "CronWorkflow", caller.tenant),
    }
}

fn or_no_signal<T>(
    listed: Result<Vec<T>, impl std::fmt::Display>,
    list: &str,
    tenant: Tenant,
) -> Vec<T> {
    listed.unwrap_or_else(|error| {
        tracing::warn!(
            list,
            %tenant,
            %error,
            "Argo list for the connector instance list did not complete. The list shows its rows without the signals of this list."
        );
        Vec::new()
    })
}

pub(crate) async fn get(
    caller: &Caller<'_>,
    instance: &Instance,
) -> Result<ConnectorInstance, Error> {
    caller.store.ok_or(Error::Unavailable)?;
    one(caller, instance, None, rows::rows)
        .await?
        .into_iter()
        .find(|row| instance.matches(&row.connector, &row.source_id))
        .ok_or(Error::NotFound)
}

pub(crate) async fn create(
    caller: &Caller<'_>,
    request: CreateRequest,
) -> Result<ConnectorInstance, Error> {
    let form = NewInstance::parse(caller.catalog, &request).map_err(Error::Invalid)?;
    let store = caller.store.ok_or(Error::Unavailable)?;

    // INVARIANT: held from the read of the names and of the count to the write.
    let names = store.hold_names().await?;
    let stored = store.list(caller.tenant).await?;
    if is_name_in_use(&stored, &form.instance, &form.display_name) {
        return Err(Conflict::DisplayNameInUse.into());
    }
    if stored.len() >= INSTANCE_LIMIT {
        return Err(Conflict::Limit.into());
    }
    let created = store
        .create(&Write {
            tenant: caller.tenant,
            instance: &form.instance,
            display_name: &form.display_name,
            data: &form.data,
            created_by: &caller.person,
            author: &caller.person,
            at: Utc::now(),
        })
        .await?;
    drop(names);

    submit_run(caller, &form.instance).await;
    Ok(rows::written(caller.catalog, created, Utc::now()))
}

pub(crate) async fn update(
    caller: &Caller<'_>,
    instance: &Instance,
    revision: &Revision,
    patch: PatchRequest,
) -> Result<Update, Error> {
    let store = caller.store.ok_or(Error::Unavailable)?;
    let (stored, entry) = editable(caller, store, instance).await?;

    let display_name = DisplayName::parse(
        patch
            .display_name
            .as_deref()
            .unwrap_or(&stored.display_name),
    );
    let fields = stored.data.validate_patch(entry, &patch.fields);
    let send_again = stored.data.secrets_to_send_again(entry, &patch.fields);
    let (Some(display_name), Ok(fields), true) = (&display_name, &fields, send_again.is_empty())
    else {
        let mut violations = Vec::new();
        if display_name.is_none() {
            violations.push(Violation::new("display_name", DISPLAY_NAME));
        }
        violations.extend(fields.err().unwrap_or_default());
        violations.extend(send_again);
        return Err(Error::Invalid(violations));
    };

    let data = fields.encode_over(&stored.data, &patch.fields);
    if stored.data == data && display_name.as_str() == stored.display_name {
        let current = get(caller, instance).await?;
        if current.revision.as_deref() != Some(revision.as_str()) {
            return Err(Error::Stale);
        }
        return Ok(Update::Unchanged(current));
    }

    // INVARIANT: held from the read of the names to the write.
    let names = if display_name.is_same_name(&stored.display_name) {
        None
    } else {
        let names = store.hold_names().await?;
        if is_name_in_use(&store.list(caller.tenant).await?, instance, display_name) {
            return Err(Conflict::DisplayNameInUse.into());
        }
        Some(names)
    };
    let changed = store
        .update(
            &stored.name,
            &Write {
                tenant: caller.tenant,
                instance,
                display_name,
                data: &data,
                created_by: stored.created_by.as_deref().unwrap_or(&caller.person),
                author: &caller.person,
                at: Utc::now(),
            },
            revision,
        )
        .await?;
    drop(names);

    submit_run(caller, instance).await;
    Ok(Update::Written(rows::written(
        caller.catalog,
        changed,
        Utc::now(),
    )))
}

fn is_name_in_use(stored: &[Stored], instance: &Instance, name: &DisplayName) -> bool {
    stored.iter().any(|other| {
        other.managed_by == ManagedBy::ConnectorsApi
            && other.instance.connector() == instance.connector()
            && other.instance.source_id() != instance.source_id()
            && name.is_same_name(&other.display_name)
    })
}

pub(crate) async fn delete(
    caller: &Caller<'_>,
    instance: &Instance,
    revision: &Revision,
) -> Result<(), Error> {
    let store = caller.store.ok_or(Error::Unavailable)?;
    let (stored, _) = editable(caller, store, instance).await?;
    store.delete(&stored.name, revision).await?;
    submit_run(caller, instance).await;
    Ok(())
}

async fn editable<'a>(
    caller: &Caller<'a>,
    store: &dyn ConnectorStore,
    instance: &Instance,
) -> Result<(Stored, &'a CatalogEntry), Error> {
    let entry = caller.catalog.entry(instance.connector());
    match (store.get(caller.tenant, instance).await?, entry) {
        (Some(stored), Some(entry)) if !rows::read_only(stored.managed_by, Some(entry)) => {
            Ok((stored, entry))
        }
        (Some(_), _) => Err(Conflict::ReadOnly.into()),
        (None, _) => {
            let rows = one(caller, instance, Some(Vec::new()), rows::rows).await?;
            let known = rows
                .iter()
                .any(|row| instance.matches(&row.connector, &row.source_id));
            Err(if known {
                Conflict::ReadOnly.into()
            } else {
                Error::NotFound
            })
        }
    }
}

async fn submit_run(caller: &Caller<'_>, instance: &Instance) {
    if let Err(error) =
        reconcile_run::start(caller.cluster, caller.slots, caller.tenant, instance).await
    {
        tracing::warn!(
            connector = instance.connector(),
            source_id = instance.source_id(),
            %error,
            "Reconcile run submit for the connector instance did not complete. The reconcile loop applies the change at its next tick."
        );
    }
}

#[derive(Debug)]
struct NewInstance {
    instance: Instance,
    display_name: DisplayName,
    data: SecretData,
}

impl NewInstance {
    fn parse(catalog: &ConnectorCatalog, request: &CreateRequest) -> Result<Self, Vec<Violation>> {
        let mut violations = Vec::new();
        let entry = addable(catalog, &request.connector)
            .map_err(|problem| violations.push(Violation::new("connector", problem)))
            .ok();
        let display_name = DisplayName::parse(&request.display_name);
        if display_name.is_none() {
            violations.push(Violation::new("display_name", DISPLAY_NAME));
        }
        let fields = match entry.map(|entry| Fields::validate(entry, &request.fields)) {
            Some(Ok(fields)) => Some(fields),
            Some(Err(problems)) => {
                violations.extend(problems);
                None
            }
            None => None,
        };

        let (Some(display_name), Some(fields)) = (display_name, fields) else {
            return Err(violations);
        };
        let source_id = generate_source_id(&request.connector);
        let instance =
            Instance::parse(&request.connector, &source_id).map_err(|violation| vec![violation])?;
        Ok(Self {
            instance,
            display_name,
            data: fields.encode(),
        })
    }
}

fn addable<'a>(catalog: &'a ConnectorCatalog, connector: &str) -> Result<&'a CatalogEntry, String> {
    if let Some(main) = catalog.main_of(connector) {
        return Err(format!(
            "This connector comes with {0}. Add {0}.",
            main.name
        ));
    }
    let entry = catalog.entry(connector).ok_or(UNKNOWN_CONNECTOR)?;
    if !entry.ui_supported {
        return Err(OPERATOR_ONLY.to_owned());
    }
    Ok(entry)
}
