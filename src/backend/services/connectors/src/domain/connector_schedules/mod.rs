pub(crate) mod apply;
pub(crate) mod dto;
mod instance;
pub(crate) mod lock;
mod membership;
mod repository;
pub(crate) mod resources;
pub(crate) mod resources_capacity;
mod suspension;
mod timing;
pub(crate) mod validation;
pub(crate) mod workflow;

use std::sync::Arc;
use std::time::Duration;

use sea_orm::DatabaseConnection;
use tracing::Instrument;
use uuid::Uuid;

use crate::domain::connector_status::resume_gate;
use crate::infra::cluster::Cluster;
use crate::infra::db::entities::connector_schedules::Model;
use dto::{RequestedSchedule, ScheduleResponse};
pub(crate) use instance::{Instance, SLUG_MAX_CHARS, SLUG_PATTERN, Tenant, is_slug};
use resources::{ResourcePatch, ResourceState, Resources};
pub(crate) use suspension::Pauses;
use validation::Crons;

pub(crate) const DB_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("The connector was not found.")]
    NotFound {
        connector: String,
        source_id: String,
    },
    #[error("If-Match is required")]
    MissingMatch,
    #[error("If-Match must be a single quoted decimal ETag")]
    InvalidMatch,
    #[error("If-Match must be a single quoted suspension ETag")]
    InvalidSuspensionMatch,
    #[error("The schedule changed. Reload the page and try again.")]
    SuspensionStale,
    #[error("schedule revision does not match If-Match")]
    Stale(u64),
    #[error("schedule revision is exhausted")]
    RevisionExhausted,
    #[error("{0}")]
    Invalid(#[from] validation::Violation),
    #[error("{0}")]
    UnschedulableResources(resources_capacity::Refusal),
    #[error("schedule database read or write failed")]
    Database(#[from] sea_orm::DbErr),
    #[error("schedule lock failed")]
    Lock(#[from] sea_orm::sqlx::Error),
    #[error("schedule lock is busy")]
    LockBusy,
    #[error("sync history read failed")]
    SyncHistory(#[from] insight_clickhouse::Error),
    #[error("stored schedule is invalid")]
    StoredCrons(serde_json::Error),
    #[error("stored resource settings are invalid")]
    StoredResources(serde_json::Error),
    #[error("The resource settings did not change. Try again. If this repeats, ask your operator.")]
    ResourcesNotChanged(String),
    #[error(
        "The resource settings are saved but not in use yet. If this lasts, ask your operator."
    )]
    ResourceRestoreFailed(String),
    #[error("cluster read failed: {0}")]
    Cluster(#[from] crate::infra::cluster::Error),
    #[error("The schedule did not change. Try again. If this repeats, ask your operator.")]
    NotChanged(Failure),
    #[error("The schedule is saved but not in use yet. If this lasts, ask your operator.")]
    RestoreFailed(String),
    #[error("The default schedule is not known yet. Try again after the next check.")]
    ResetUnavailable,
    #[error("This connector is not ready to sync yet.")]
    SuspensionUnavailable,
    #[error("There is no pause that you can end.")]
    ResumeUnavailable,
    #[error("The change could not be confirmed. Reload the page and try again.")]
    SuspensionUnconfirmed,
    #[error("schedule save task failed")]
    Task(#[from] tokio::task::JoinError),
    #[error("sync job name must be at most 52 characters")]
    WorkflowName,
    #[error("CronWorkflow identity does not match")]
    ClusterIdentity,
}

#[derive(Debug)]
pub(crate) enum Failure {
    Refused(String),
    Other(String),
}

impl Failure {
    fn into_reason(self) -> String {
        match self {
            Self::Refused(reason) | Self::Other(reason) => reason,
        }
    }
}

impl Error {
    fn before_write(self) -> Self {
        if matches!(
            self,
            Self::Database(sea_orm::DbErr::ConnectionAcquire(
                sea_orm::ConnAcquireErr::Timeout
            )) | Self::Lock(sea_orm::sqlx::Error::PoolTimedOut)
        ) {
            Self::LockBusy
        } else {
            self
        }
    }
}

const RESOURCES_UNREADABLE: &str = "The resource settings in use cannot be read now.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Revision(u64);

impl Revision {
    pub(crate) fn parse(raw: Option<&str>) -> Result<Self, Error> {
        let raw = raw.ok_or(Error::MissingMatch)?;
        let digits = raw
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .ok_or(Error::InvalidMatch)?;
        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return Err(Error::InvalidMatch);
        }
        digits.parse().map(Self).map_err(|_| Error::InvalidMatch)
    }
}

#[derive(Debug)]
pub(crate) enum Change {
    Put(Crons),
    Resources(ResourcePatch),
    Delete,
}

pub(crate) async fn require_configured(
    ch: &insight_clickhouse::Client,
    tenant: Tenant,
    instance: &Instance,
) -> Result<(), Error> {
    membership::require(ch, tenant, instance).await
}

pub(crate) async fn pauses(
    db: &DatabaseConnection,
    cluster: &Cluster,
    tenant: Tenant,
) -> Result<Pauses, Error> {
    suspension::read_tenant(db, cluster, tenant).await
}

pub(crate) async fn instance_pauses(
    db: &DatabaseConnection,
    cluster: &Cluster,
    tenant: Tenant,
    instances: &[Instance],
) -> Result<Pauses, Error> {
    suspension::read_instances(db, cluster, tenant, instances).await
}

pub(crate) async fn get(
    db: &DatabaseConnection,
    timeout: Duration,
    ch: &insight_clickhouse::Client,
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
) -> Result<ScheduleResponse, Error> {
    require_readable(db, timeout, ch, tenant, instance).await?;
    let row = repository::read(db, timeout, tenant, instance).await?;
    let mut suspension = suspension::read(db, cluster, tenant, instance).await?;
    let observed = apply::observe(cluster, tenant, instance).await?;
    apply::log_resource_error(instance, &observed);
    suspension.take_legacy(&observed);
    let pending = suspension.pending(&observed);
    let mut response = response(instance, row, observed)?;
    suspension.attach(&mut response, pending);
    timing::enrich(&mut response, cluster).await;
    Ok(response)
}

async fn require_readable(
    db: &DatabaseConnection,
    timeout: Duration,
    ch: &insight_clickhouse::Client,
    tenant: Tenant,
    instance: &Instance,
) -> Result<(), Error> {
    match membership::require(ch, tenant, instance).await {
        Ok(()) => Ok(()),
        Err(Error::NotFound { .. })
            if repository::read(db, timeout, tenant, instance)
                .await?
                .is_some() =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub(crate) async fn set_suspension(
    state: &Arc<crate::api::AppState>,
    tenant: Tenant,
    instance: &Instance,
    suspended: bool,
    etag: String,
    caller: Uuid,
) -> Result<ScheduleResponse, Error> {
    membership::require(&state.ch, tenant, instance).await?;
    let state = Arc::clone(state);
    let instance = instance.clone();
    tokio::spawn(
        async move {
            set_suspension_locked(&state, tenant, &instance, suspended, &etag, caller).await
        }
        .in_current_span(),
    )
    .await?
}

async fn set_suspension_locked(
    state: &crate::api::AppState,
    tenant: Tenant,
    instance: &Instance,
    suspended: bool,
    etag: &str,
    caller: Uuid,
) -> Result<ScheduleResponse, Error> {
    let _permit = slot(&state.schedule_slots).await?;
    let guard = lock::acquire(&state.db, tenant, instance)
        .await
        .map_err(Error::before_write)?;
    let cluster = state.cluster.for_save();
    let result = async {
        let row = repository::read(&state.db, state.schedule_db_timeout, tenant, instance).await?;
        let mut suspension = suspension::read(&state.db, &cluster, tenant, instance).await?;
        let object = apply::require_suspension_target(&cluster, tenant, instance).await?;
        if suspension.etag() != etag {
            return Err(Error::SuspensionStale);
        }
        if !suspended && !resume_gate(&suspension.causes()) {
            return Err(Error::ResumeUnavailable);
        }

        let original = apply::observation(Some(&object))?;
        suspension.take_legacy(&original);
        drop(response(instance, row.clone(), original)?);
        suspension::save(&state.db, tenant, instance, &mut suspension, suspended).await?;
        tracing::info!(
            %tenant,
            connector = instance.connector.as_str(),
            source_id = instance.source_id.as_str(),
            %caller,
            suspended,
            "The manual schedule suspension was saved."
        );

        let (observed, pending) = match apply::confirm_suspension(
            &cluster,
            tenant,
            instance,
            object,
            suspension.expected(),
            suspension.choice(),
        )
        .await
        {
            Ok((observed, _)) => (observed, false),
            Err(error) => {
                tracing::warn!(
                    %error,
                    connector = instance.connector.as_str(),
                    source_id = instance.source_id.as_str(),
                    "The saved schedule suspension awaits confirmation."
                );
                (apply::observe(&cluster, tenant, instance).await?, true)
            }
        };
        apply::log_resource_error(instance, &observed);
        let pending = pending || suspension.pending(&observed);
        let mut response = response(instance, row, observed)?;
        suspension.attach(&mut response, pending);
        Ok(response)
    }
    .await;
    release(instance, guard.release().await);
    let mut response = result?;
    timing::enrich(&mut response, &cluster).await;
    Ok(response)
}

pub(crate) async fn save(
    state: &Arc<crate::api::AppState>,
    tenant: Tenant,
    instance: &Instance,
    revision: Revision,
    change: Change,
    caller: Uuid,
) -> Result<ScheduleResponse, Error> {
    let clears = match &change {
        Change::Put(_) => false,
        Change::Delete => true,
        Change::Resources(patch) => patch.only_clears(),
    };
    if clears {
        require_readable(
            &state.db,
            state.schedule_db_timeout,
            &state.ch,
            tenant,
            instance,
        )
        .await
        .map_err(Error::before_write)?;
    } else {
        membership::require(&state.ch, tenant, instance).await?;
    }
    let state = Arc::clone(state);
    let instance = instance.clone();
    tokio::spawn(
        async move { save_locked(&state, tenant, &instance, revision, change, caller).await }
            .in_current_span(),
    )
    .await?
}

async fn save_locked(
    state: &crate::api::AppState,
    tenant: Tenant,
    instance: &Instance,
    revision: Revision,
    change: Change,
    caller: Uuid,
) -> Result<ScheduleResponse, Error> {
    // INVARIANT: keep the slot and instance lock through apply and rollback.
    let _permit = slot(&state.schedule_slots).await?;
    #[cfg(test)]
    save_hooks::checkpoint(instance, "slot").await;

    let guard = lock::acquire(&state.db, tenant, instance)
        .await
        .map_err(Error::before_write)?;
    #[cfg(test)]
    save_hooks::checkpoint(instance, "lock").await;

    let cluster = state.cluster.for_save();
    let previous = repository::read(&state.db, state.schedule_db_timeout, tenant, instance)
        .await
        .map_err(Error::before_write)?;
    let current_revision = previous.as_ref().map_or(0, |row| row.revision);
    if current_revision != revision.0 {
        return Err(Error::Stale(current_revision));
    }
    #[cfg(test)]
    save_hooks::checkpoint(instance, "revision").await;
    if matches!(change, Change::Delete) {
        apply::require_reset_target(&cluster, tenant, instance).await?;
    }
    if let Change::Resources(patch) = &change {
        let stored = Resources::stored(previous.as_ref().and_then(|row| row.resources.as_ref()))?;
        if let Err(error) = resources_capacity::validate(&cluster, instance, patch, &stored).await {
            release(instance, guard.release().await);
            return Err(error);
        }
    }
    let resources_only = matches!(change, Change::Resources(_));
    let written = repository::write(
        &state.db,
        state.schedule_db_timeout,
        tenant,
        instance,
        revision,
        change,
        caller,
    )
    .await
    .map_err(Error::before_write)?;
    #[cfg(test)]
    save_hooks::checkpoint(instance, "write").await;
    let response = apply::stored(
        &state.db,
        state.schedule_db_timeout,
        &cluster,
        tenant,
        instance,
        resources_only,
    )
    .await;
    #[cfg(test)]
    save_hooks::checkpoint(instance, "apply").await;
    let response = match response {
        Ok(response) => Ok(response),
        Err(error) if written == previous => Err(error),
        Err(error) => {
            #[cfg(test)]
            save_hooks::checkpoint(instance, "rollback").await;
            if let Err(restore) = repository::restore(
                &state.db,
                state.schedule_db_timeout,
                tenant,
                instance,
                previous,
            )
            .await
            {
                let reason = match error {
                    Error::NotChanged(failure) => failure.into_reason(),
                    Error::ResourcesNotChanged(reason) => reason,
                    error => error.to_string(),
                };
                tracing::error!(error = reason, restore = %restore, connector = instance.connector.as_str(), source_id = instance.source_id.as_str(), "schedule rollback failed");
                Err(if resources_only {
                    Error::ResourceRestoreFailed(reason)
                } else {
                    Error::RestoreFailed(reason)
                })
            } else {
                Err(error)
            }
        }
    };
    #[cfg(test)]
    save_hooks::checkpoint(instance, "release").await;
    release(instance, guard.release().await);
    #[cfg(test)]
    save_hooks::checkpoint(instance, "finished").await;
    let mut response = response?;
    timing::enrich(&mut response, &cluster).await;
    Ok(response)
}

fn release(instance: &Instance, result: Result<(), Error>) {
    if let Err(error) = result {
        tracing::error!(
            error = %error,
            connector = instance.connector.as_str(),
            source_id = instance.source_id.as_str(),
            "schedule lock release failed"
        );
    }
}

pub(crate) async fn slot(
    slots: &tokio::sync::Semaphore,
) -> Result<tokio::sync::SemaphorePermit<'_>, Error> {
    tokio::time::timeout(std::time::Duration::from_secs(5), slots.acquire())
        .await
        .map_err(|_| Error::LockBusy)?
        .map_err(|_| Error::LockBusy)
}

fn response(
    instance: &Instance,
    row: Option<Model>,
    observed: apply::Observation,
) -> Result<ScheduleResponse, Error> {
    let revision = row.as_ref().map_or(0, |row| row.revision);
    let resources = resource_state(row.as_ref(), &observed)?;
    let requested = row
        .filter(|row| row.has_schedule_revision)
        .map(|row| {
            Ok::<_, Error>(RequestedSchedule {
                crons: serde_json::from_value(row.crons).map_err(Error::StoredCrons)?,
                updated_by: row.updated_by,
                updated_at: row.updated_at,
            })
        })
        .transpose()?;
    let crons = requested.as_ref().map_or(&[][..], |r| r.crons.as_slice());
    let (status, pending_reason) =
        dto::status(crons, observed.live.as_ref(), observed.inherited.as_ref());
    let readable = observed.read_error.is_none();
    Ok(ScheduleResponse {
        connector: instance.connector.as_str().to_owned(),
        source_id: instance.source_id.as_str().to_owned(),
        revision,
        resources,
        requested,
        live: observed.live,
        suspension: None,
        inherited: observed.inherited,
        status: readable.then_some(status),
        instance_status: None,
        actions: None,
        read_error: observed.read_error,
        pending_reason: readable.then_some(pending_reason).flatten(),
        next_reconcile_at: None,
        reconcile_interval_secs: None,
    })
}

fn resource_state(
    row: Option<&Model>,
    observed: &apply::Observation,
) -> Result<ResourceState, Error> {
    use dto::ScheduleStatus::{Applied, Inherited, Paused, Pending};

    let requested = Resources::stored(row.and_then(|r| r.resources.as_ref()))?;
    let defaults = observed.resource_defaults.as_ref();
    let live = observed.resources.as_ref();
    let target = requested.resolve(&defaults.cloned().unwrap_or_default());
    let status = if observed.live.as_ref().is_some_and(|live| live.suspended) {
        Paused
    } else if !observed.matches_resources(&target) {
        Pending
    } else if requested.is_empty() {
        Inherited
    } else {
        Applied
    };
    let read_error = observed.read_error.clone().or_else(|| {
        observed
            .resource_error
            .as_ref()
            .map(|_| RESOURCES_UNREADABLE.to_owned())
    });
    Ok(ResourceState {
        requested,
        live: live.cloned(),
        inherited: defaults.cloned(),
        status: read_error.is_none().then_some(status),
        read_error,
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod live_tests;

#[cfg(test)]
pub(crate) mod save_hooks;
