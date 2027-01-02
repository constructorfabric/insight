use kube::api::DynamicObject;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use super::dto::{InheritedSchedule, LiveSchedule, ScheduleResponse};
use super::{Error, Failure, Instance, Resources, Tenant, repository, workflow};
use crate::infra::cluster::Cluster;

const UNREADABLE: &str = "the CronWorkflow could not be read back";
pub(crate) const LIVE_UNREADABLE: &str = "The schedule in use cannot be read now.";
const MISMATCH: &str = "the sync job runs a different schedule";

#[derive(Debug, Default)]
pub(crate) struct Observation {
    pub(crate) live: Option<LiveSchedule>,
    pub(crate) inherited: Option<InheritedSchedule>,
    pub(crate) read_error: Option<String>,
    pub(super) unmanaged_pause: bool,
    pub(super) suspension_choice: Option<String>,
    pub(crate) resources: Option<Resources>,
    pub(super) pod_patches: [Option<String>; 2],
    pub(crate) resource_defaults: Option<Resources>,
    pub(super) resource_error: Option<Error>,
}

impl Observation {
    pub(super) fn matches_resources(&self, target: &Resources) -> bool {
        self.resources.as_ref() == Some(target)
            && self.pod_patches == target.pod_patches().map(Some)
    }
}

pub(crate) fn observation(object: Option<&DynamicObject>) -> Result<Observation, Error> {
    let resources = object.map(workflow::live_resources).transpose();
    let resource_defaults = object.map(workflow::resource_defaults).transpose();
    let (resources, live_error) =
        resources.map_or_else(|error| (None, Some(error)), |value| (value, None));
    let (resource_defaults, defaults_error) =
        resource_defaults.map_or_else(|error| (None, Some(error)), |value| (value, None));

    Ok(Observation {
        live: object.map(workflow::live).transpose()?,
        inherited: object.and_then(workflow::inherited),
        read_error: None,
        unmanaged_pause: object.is_some_and(workflow::unmanaged_pause),
        suspension_choice: object
            .and_then(workflow::suspension_choice)
            .map(str::to_owned),
        resources,
        pod_patches: object.map_or_else(Default::default, workflow::live_pod_patches),
        resource_defaults,
        resource_error: live_error.or(defaults_error),
    })
}

pub(crate) fn log_resource_error(instance: &Instance, observed: &Observation) {
    if let Some(error) = &observed.resource_error {
        tracing::warn!(
            %error,
            connector = instance.connector.as_str(),
            source_id = instance.source_id.as_str(),
            "Resource settings read of the sync job failed. The status of the resource settings is not known."
        );
    }
}

async fn read(
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
) -> Result<Option<DynamicObject>, Error> {
    if !cluster.enabled() {
        return Err(crate::infra::cluster::Error::Disabled.into());
    }
    let object = cluster.get(&instance.workflow_name(tenant)?).await?;
    if object
        .as_ref()
        .is_some_and(|o| !workflow::identity_matches(o, instance, &cluster.namespace, tenant))
    {
        return Err(Error::ClusterIdentity);
    }
    Ok(object)
}

pub(super) async fn require_suspension_target(
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
) -> Result<DynamicObject, Error> {
    read(cluster, tenant, instance)
        .await?
        .ok_or(Error::SuspensionUnavailable)
}

pub(super) async fn confirm_suspension(
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
    mut object: DynamicObject,
    suspended: bool,
    choice: &str,
) -> Result<(Observation, bool), Error> {
    let initial = workflow::live(&object)?;
    let expected_etag = initial.suspension_etag.as_deref();
    let uid = object.metadata.uid.clone();
    let revision = Uuid::now_v7();
    let name = instance.workflow_name(tenant)?;
    let changed = initial.suspended != suspended;

    for attempt in 0..=1 {
        let patch = workflow::patch_suspension(&object, suspended, revision, choice)?;
        let result = cluster.patch(&name, &patch).await;
        let retryable = result
            .as_ref()
            .is_err_and(crate::infra::cluster::Error::conflict);
        let ambiguous = result.as_ref().is_err_and(|error| !error.refused());
        if let Err(error) = &result {
            tracing::warn!(
                %error,
                connector = instance.connector.as_str(),
                source_id = instance.source_id.as_str(),
                "The sync job suspension patch failed."
            );
        }
        object = read_suspension_target(cluster, tenant, instance).await?;
        let mut live = workflow::live(&object)?;
        if ambiguous && live.suspension_etag.as_deref() == expected_etag {
            fence(cluster, &object).await.ok();
            object = read_suspension_target(cluster, tenant, instance).await?;
            live = workflow::live(&object)?;
        }
        let etag = live.suspension_etag.as_deref();
        if etag.is_some()
            && object.metadata.uid == uid
            && workflow::suspension_revision(&object) == revision
            && workflow::suspension_choice(&object) == Some(choice)
            && live.suspended == suspended
        {
            return Ok((observation(Some(&object))?, changed));
        }
        if etag != expected_etag {
            return Err(Error::SuspensionStale);
        }
        if !retryable || attempt == 1 {
            break;
        }
    }
    Err(Error::SuspensionUnconfirmed)
}

async fn read_suspension_target(
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
) -> Result<DynamicObject, Error> {
    read(cluster, tenant, instance)
        .await
        .map_err(|_| Error::SuspensionUnconfirmed)?
        .ok_or(Error::SuspensionUnconfirmed)
}

pub(super) async fn observe(
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
) -> Result<Observation, Error> {
    let result = async { observation(read(cluster, tenant, instance).await?.as_ref()) }.await;
    Ok(result.unwrap_or_else(|error: Error| {
        tracing::warn!(%error, connector = instance.connector.as_str(), source_id = instance.source_id.as_str(), "Sync job read failed.");
        Observation {
            read_error: Some(LIVE_UNREADABLE.to_owned()),
            ..Observation::default()
        }
    }))
}

pub(super) async fn require_reset_target(
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
) -> Result<(), Error> {
    let object = read(cluster, tenant, instance).await.map_err(|error| {
        tracing::error!(%error, connector = instance.connector.as_str(), source_id = instance.source_id.as_str(), "Sync job read before a schedule reset failed.");
        Error::NotChanged(Failure::Other(error.to_string()))
    })?;
    if object
        .as_ref()
        .is_some_and(|object| workflow::inherited(object).is_none())
    {
        return Err(Error::ResetUnavailable);
    }
    Ok(())
}

pub(super) async fn stored(
    db: &DatabaseConnection,
    timeout: std::time::Duration,
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
    resources_only: bool,
) -> Result<ScheduleResponse, Error> {
    let row = repository::read(db, timeout, tenant, instance).await?;
    let mut suspension = super::suspension::read(db, cluster, tenant, instance).await?;
    let revision = row.as_ref().map_or(0, |r| r.revision);
    let requested = row
        .as_ref()
        .map(|r| serde_json::from_value::<Vec<String>>(r.crons.clone()).map_err(Error::StoredCrons))
        .transpose()?
        .unwrap_or_default();
    let resources = Resources::stored(row.as_ref().and_then(|r| r.resources.as_ref()))?;
    let intent = if resources_only {
        Intent::Resources(&resources)
    } else {
        Intent::Schedule(&requested)
    };
    let (observed, failure) = attempt_change(cluster, tenant, instance, intent, revision).await;
    if let Some(failure) = failure {
        return Err(if resources_only {
            Error::ResourcesNotChanged(failure.into_reason())
        } else {
            Error::NotChanged(failure)
        });
    }
    log_resource_error(instance, &observed);
    suspension.take_legacy(&observed);
    let pending = suspension.pending(&observed);
    let mut response = super::response(instance, row, observed)?;
    suspension.attach(&mut response, pending);
    Ok(response)
}

#[derive(Debug, Clone, Copy)]
enum Intent<'a> {
    Schedule(&'a [String]),
    Resources(&'a Resources),
}

impl Intent<'_> {
    fn target(self, observed: &Observation) -> Option<Target> {
        match self {
            Self::Schedule(requested) => workflow::desired(
                requested,
                observed
                    .inherited
                    .as_ref()
                    .map(|schedule| InheritedSchedule {
                        crons: schedule.crons.clone(),
                        origin: schedule.origin,
                    }),
            )
            .map(Target::Schedule),
            Self::Resources(requested) => observed
                .resource_defaults
                .as_ref()
                .map(|defaults| Target::Resources(requested.resolve(defaults))),
        }
    }

    fn missing_target(self, observed: &Observation) -> (&'static str, Option<&Error>) {
        match self {
            Self::Schedule(_) => (
                "Reset requires the deployment schedule annotation; run reconcile before resetting",
                None,
            ),
            Self::Resources(_) => (
                "the deployment resource settings are invalid",
                observed.resource_error.as_ref(),
            ),
        }
    }

    fn unchanged(self, live: &Observation, previous: &Observation) -> bool {
        match self {
            Self::Schedule(_) => {
                live.live
                    .as_ref()
                    .zip(previous.live.as_ref())
                    .is_some_and(|(live, previous)| {
                        live.crons == previous.crons
                            && live.timezone == previous.timezone
                            && live.origin == previous.origin
                    })
            }
            Self::Resources(_) => {
                live.resources == previous.resources && live.pod_patches == previous.pod_patches
            }
        }
    }
}

#[derive(Debug)]
enum Target {
    Schedule(InheritedSchedule),
    Resources(Resources),
}

impl Target {
    fn matches(&self, observed: &Observation) -> bool {
        match self {
            Self::Schedule(target) => observed
                .live
                .as_ref()
                .is_some_and(|live| workflow::matches(live, target)),
            Self::Resources(target) => observed.matches_resources(target),
        }
    }

    fn patch(&self, object: &DynamicObject) -> Result<serde_json::Value, Error> {
        match self {
            Self::Schedule(target) => workflow::patch(object, target),
            Self::Resources(target) => workflow::patch_resources(object, target),
        }
    }

    fn log_change(&self, revision: u64, instance: &Instance, previous: &Observation) {
        match self {
            Self::Schedule(target) => {
                log_change(revision, instance, previous.live.as_ref(), target);
            }
            Self::Resources(target) => tracing::info!(
                connector = instance.connector.as_str(), source_id = instance.source_id.as_str(),
                from_resources = ?previous.resources, to_resources = ?target, revision,
                "The sync job resource settings changed."
            ),
        }
    }
}

#[derive(Debug, Default)]
enum PatchOutcome {
    #[default]
    NotSent,
    Postponed,
    Refused,
    Unconfirmed(Observation),
    Accepted(Observation),
}

#[cfg(test)]
async fn attempt(
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
    requested: &[String],
    revision: u64,
) -> (Observation, Option<String>) {
    let (observed, failure) = attempt_change(
        cluster,
        tenant,
        instance,
        Intent::Schedule(requested),
        revision,
    )
    .await;
    (observed, failure.map(Failure::into_reason))
}

async fn attempt_change(
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
    intent: Intent<'_>,
    revision: u64,
) -> (Observation, Option<Failure>) {
    let mut target = match intent {
        Intent::Schedule(_) => intent.target(&Observation::default()),
        Intent::Resources(_) => None,
    };
    let mut outcome = PatchOutcome::NotSent;
    let (observed, failure) = attempt_once(
        cluster,
        tenant,
        instance,
        intent,
        revision,
        &mut target,
        &mut outcome,
    )
    .await;
    let Some(reason) = failure else {
        return (observed, None);
    };
    #[cfg(test)]
    super::save_hooks::checkpoint(instance, "confirm").await;
    let object = read(cluster, tenant, instance).await;
    let confirmed = match &object {
        Ok(object) => observation(object.as_ref()).map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    }
    .unwrap_or_else(|message| {
        if !matches!(outcome, PatchOutcome::NotSent) {
            log_unreadable(instance, &message);
        }
        unreadable(&message).0
    });
    if target
        .as_ref()
        .is_some_and(|target| target.matches(&confirmed))
    {
        if let PatchOutcome::Unconfirmed(previous) = &outcome
            && let Some(target) = &target
        {
            target.log_change(revision, instance, previous);
        }
        return (confirmed, None);
    }
    let (PatchOutcome::Unconfirmed(previous) | PatchOutcome::Accepted(previous)) = &outcome else {
        let failure = if matches!(outcome, PatchOutcome::Refused) {
            Failure::Refused(reason)
        } else {
            Failure::Other(reason)
        };
        return (observed, Some(failure));
    };
    if confirmed.live.is_none() || !intent.unchanged(&confirmed, previous) {
        return (confirmed, None);
    }
    let Ok(Some(object)) = object else {
        return (confirmed, None);
    };
    if fence(cluster, &object).await.is_ok() {
        if matches!(outcome, PatchOutcome::Accepted(_)) && observed.read_error.is_none() {
            tracing::error!(
                reason,
                connector = instance.connector.as_str(),
                source_id = instance.source_id.as_str(),
                "The sync job did not take the accepted change."
            );
        }
        return (confirmed, Some(Failure::Other(reason)));
    }
    let observed = observe(cluster, tenant, instance).await.unwrap_or_default();
    if let PatchOutcome::Unconfirmed(previous) = &outcome
        && let Some(target) = &target
        && target.matches(&observed)
    {
        target.log_change(revision, instance, previous);
    }
    (observed, None)
}

async fn fence(cluster: &Cluster, object: &DynamicObject) -> Result<(), Error> {
    let name = object
        .metadata
        .name
        .as_deref()
        .ok_or(Error::ClusterIdentity)?;
    let uid = object
        .metadata
        .uid
        .as_deref()
        .ok_or(Error::ClusterIdentity)?;
    let version = object
        .metadata
        .resource_version
        .as_deref()
        .ok_or(Error::ClusterIdentity)?;
    let patch = serde_json::json!({"metadata": {
        "uid": uid,
        "resourceVersion": version,
        "annotations": {"insight.cyberfabric.com/schedule-fence": uuid::Uuid::new_v4().to_string()}
    }});
    cluster.patch(name, &patch).await?;
    Ok(())
}

async fn attempt_once(
    cluster: &Cluster,
    tenant: Tenant,
    instance: &Instance,
    intent: Intent<'_>,
    revision: u64,
    attempted_target: &mut Option<Target>,
    outcome: &mut PatchOutcome,
) -> (Observation, Option<String>) {
    for retry in [true, false] {
        let object = match read(cluster, tenant, instance).await {
            Ok(Some(object)) => object,
            Ok(None) => return (Observation::default(), None),
            Err(error) => {
                tracing::error!(%error, connector = instance.connector.as_str(), source_id = instance.source_id.as_str(), "Sync job read failed.");
                return unreadable(&error.to_string());
            }
        };
        let observed = match observation(Some(&object)) {
            Ok(observed) => observed,
            Err(error) => {
                tracing::error!(%error, connector = instance.connector.as_str(), source_id = instance.source_id.as_str(), "Sync job read failed.");
                return unreadable(&error.to_string());
            }
        };
        let Some(target) = intent.target(&observed) else {
            let (message, cause) = intent.missing_target(&observed);
            tracing::error!(
                reason = message,
                error = cause.map(tracing::field::display),
                connector = instance.connector.as_str(),
                source_id = instance.source_id.as_str(),
                "The sync job has no target for the change."
            );
            return (observed, Some(message.to_owned()));
        };
        let target = attempted_target.insert(target);
        if target.matches(&observed) {
            return (observed, None);
        }
        let patch = match target.patch(&object) {
            Ok(patch) => patch,
            Err(error) => {
                tracing::error!(%error, connector = instance.connector.as_str(), source_id = instance.source_id.as_str(), "The patch of the sync job is not valid.");
                return (
                    observed,
                    Some(format!("the cluster refused the change: {error}")),
                );
            }
        };
        let name = object.metadata.name.as_deref().unwrap_or_default();
        #[cfg(test)]
        super::save_hooks::checkpoint(instance, "patch").await;
        match cluster.patch(name, &patch).await {
            Err(error) if retry && error.conflict() => {
                *outcome = PatchOutcome::Postponed;
                continue;
            }
            Err(error) => {
                tracing::error!(error = %error, connector = instance.connector.as_str(), source_id = instance.source_id.as_str(), "schedule patch failed");
                let message = if error.refused() {
                    *outcome = if error.refused_for_good() {
                        PatchOutcome::Refused
                    } else {
                        PatchOutcome::Postponed
                    };
                    format!("the cluster refused the change: {error}")
                } else if error.server_error() {
                    format!("the cluster returned an error: {error}")
                } else {
                    format!("the cluster did not answer in time or its answer was lost: {error}")
                };
                if !error.refused() {
                    *outcome = PatchOutcome::Unconfirmed(observed);
                }
                let observed = observation(Some(&object)).unwrap_or_default();
                return (observed, Some(message));
            }
            Ok(()) => {}
        }
        #[cfg(test)]
        super::save_hooks::checkpoint(instance, "readback").await;
        target.log_change(revision, instance, &observed);
        *outcome = PatchOutcome::Accepted(observed);
        return match read(cluster, tenant, instance).await {
            Ok(Some(readback)) if readback.metadata.uid == object.metadata.uid => {
                match observation(Some(&readback)) {
                    Ok(observation) => {
                        let matched = target.matches(&observation);
                        let mismatch = match target {
                            Target::Schedule(_) => MISMATCH,
                            Target::Resources(_) => "the sync job uses different resource settings",
                        };
                        (observation, (!matched).then(|| mismatch.to_owned()))
                    }
                    Err(error) => unreadable_readback(instance, &error.to_string()),
                }
            }
            Ok(_) => unreadable_readback(instance, UNREADABLE),
            Err(error) => unreadable_readback(instance, &error.to_string()),
        };
    }
    unreadable_readback(instance, UNREADABLE)
}

fn log_unreadable(instance: &Instance, message: &str) {
    tracing::warn!(
        error = message,
        connector = instance.connector.as_str(),
        source_id = instance.source_id.as_str(),
        "Sync job read failed."
    );
}

fn unreadable_readback(instance: &Instance, message: &str) -> (Observation, Option<String>) {
    log_unreadable(instance, message);
    unreadable(message)
}

fn unreadable(message: &str) -> (Observation, Option<String>) {
    (
        Observation {
            read_error: Some(LIVE_UNREADABLE.to_owned()),
            ..Observation::default()
        },
        Some(format!("the sync job cannot be read: {message}")),
    )
}

fn log_change(
    revision: u64,
    instance: &Instance,
    before: Option<&LiveSchedule>,
    target: &InheritedSchedule,
) {
    let Some(before) = before else {
        return;
    };
    tracing::info!(connector = instance.connector.as_str(), source_id = instance.source_id.as_str(), from_crons = ?before.crons, to_crons = ?target.crons, revision, "sync job schedule changed");
}

#[cfg(test)]
mod tests;
