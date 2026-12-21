pub(crate) mod dto;
mod fields;
mod model;
mod network;
mod reason;
mod reconcile_run;
mod rows;
pub(crate) mod store;

use chrono::Utc;
use insight_clickhouse::Scoped;
use tokio::sync::Semaphore;

use crate::domain::connector_catalog::{CatalogEntry, ConnectorCatalog};
use crate::domain::connector_health::read_health;
use crate::domain::connector_schedules::validation::Violation;
use crate::domain::connector_schedules::{Instance, Tenant};
use crate::infra::cluster::Cluster;
use dto::{ConnectorInstance, CreateRequest, PatchRequest};
pub(crate) use fields::{Fields, SecretData, StoredData};
use model::SourceId;
pub(crate) use model::{DisplayName, ManagedBy, Revision};
use store::{ConnectorStore, StoreError, Stored, Write};

const INSTANCE_LIMIT: usize = 20;
const DISPLAY_NAME: &str = "Enter a name of 1 to 100 characters.";
const SOURCE_ID: &str = "Enter lowercase letters, digits and hyphens, 63 characters or fewer, that start and end with a letter or a digit.";
const UNKNOWN_CONNECTOR: &str = "Choose a connector from the catalog.";
const OPERATOR_ONLY: &str = "Only an operator can add this connector.";

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("The connector instance was not found.")]
    NotFound,
    #[error("The request has fields with problems.")]
    Invalid(Vec<Violation>),
    #[error(transparent)]
    Conflict(#[from] Conflict),
    #[error("The connector instance changed after it was read. Reload it and try again.")]
    Stale,
    #[error("Connector management is not available on this install.")]
    Unavailable,
    #[error(transparent)]
    Store(StoreError),
    #[error(transparent)]
    StoreRefused(StoreError),
    #[error(transparent)]
    Ledger(#[from] insight_clickhouse::Error),
}

#[derive(Debug, Clone, Copy, thiserror::Error)]
pub(crate) enum Conflict {
    #[error("Another connector instance of this tenant uses this source id.")]
    SourceIdInUse,
    #[error("The tenant has the largest number of connector instances it can have.")]
    Limit,
    #[error(
        "An operator manages this connector instance. Only an operator can change or delete it."
    )]
    ReadOnly,
}

impl Conflict {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::SourceIdInUse => "SOURCE_ID_IN_USE",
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
    pub(crate) cluster: &'a Cluster,
    pub(crate) slots: &'a Semaphore,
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
    let stored = store.list(caller.tenant).await?;
    with_health(caller, stored).await
}

async fn with_health(
    caller: &Caller<'_>,
    stored: Vec<Stored>,
) -> Result<Vec<ConnectorInstance>, Error> {
    let health = read_health(caller.ledger).await?;
    Ok(rows::rows(
        caller.catalog,
        caller.tenant,
        stored,
        &health.summaries,
    ))
}

pub(crate) async fn get(
    caller: &Caller<'_>,
    instance: &Instance,
) -> Result<ConnectorInstance, Error> {
    list(caller)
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

    let existing = store.list(caller.tenant).await?;
    let at_limit = existing.len() >= INSTANCE_LIMIT;
    let listed = with_health(caller, existing).await?;
    // INVARIANT: not atomic for a Secret of another name shape until every Secret has the API name shape.
    // SAFETY: reconcile prefers this Secret to an operator Secret of the app namespace, which only the ledger shows.
    if listed
        .iter()
        .any(|row| row.source_id == form.instance.source_id())
    {
        return Err(Conflict::SourceIdInUse.into());
    }
    if at_limit {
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
    submit_run(caller, &form.instance).await;
    Ok(rows::pending(caller.catalog, created))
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
    submit_run(caller, instance).await;
    Ok(Update::Written(rows::pending(caller.catalog, changed)))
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
            let listed = list(caller).await?;
            let known = listed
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
        let source_id = match request.source_id.as_deref() {
            Some(raw) => SourceId::parse(raw),
            None => display_name
                .as_ref()
                .and_then(|name| SourceId::derive(&request.connector, name)),
        };
        if source_id.is_none() && (request.source_id.is_some() || display_name.is_some()) {
            violations.push(Violation::new("source_id", SOURCE_ID));
        }
        let fields = match entry.map(|entry| Fields::validate(entry, &request.fields)) {
            Some(Ok(fields)) => Some(fields),
            Some(Err(problems)) => {
                violations.extend(problems);
                None
            }
            None => None,
        };

        let (Some(display_name), Some(source_id), Some(fields)) = (display_name, source_id, fields)
        else {
            return Err(violations);
        };
        let instance = Instance::parse(&request.connector, source_id.as_str())
            .map_err(|_| vec![Violation::new("source_id", SOURCE_ID)])?;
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
