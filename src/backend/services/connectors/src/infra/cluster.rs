pub(crate) mod capacity;

use std::collections::HashSet;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{
    ApiResource, DynamicObject, GroupVersionKind, ListParams, ObjectList, Patch, PatchParams,
};
use kube::{Api, Client};
use serde_json::Value;

const SAVE_CALL_TIMEOUT: Duration = Duration::from_secs(3);
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
const PAGE_SIZE: u32 = 100;
const MAX_OBJECTS: usize = 10_000;
const MAX_TENANT_OBJECTS: u32 = 1_000;
const SYNC_SELECTOR: &str = "app.kubernetes.io/component=connector-sync";

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("cluster request failed: {0}")]
    Api(#[from] kube::Error),
    #[error("cluster request timed out")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("cluster connection is unavailable")]
    Disabled,
    #[error("the list has more objects than its limit")]
    Limit,
    #[error("node allocatable resources are unavailable")]
    NodeCapacity,
}

impl Error {
    pub(crate) fn refused(&self) -> bool {
        matches!(self, Self::Api(kube::Error::Api(response)) if (400..500).contains(&response.code))
            || matches!(self, Self::Disabled)
    }

    pub(crate) fn conflict(&self) -> bool {
        matches!(self, Self::Api(kube::Error::Api(response)) if response.code == 409)
    }

    pub(crate) fn refused_for_good(&self) -> bool {
        let retry_can_pass = matches!(self, Self::Api(kube::Error::Api(response)) if matches!(response.code, 409 | 429));
        self.refused() && !retry_can_pass
    }

    pub(crate) fn server_error(&self) -> bool {
        matches!(self, Self::Api(kube::Error::Api(response)) if (500..600).contains(&response.code))
    }
}

#[derive(Clone)]
pub(crate) struct Cluster {
    api: Option<Api<DynamicObject>>,
    pub(crate) client: Option<Client>,
    pub(crate) airbyte_namespace: String,
    pub(crate) airbyte_placement: capacity::AirbytePlacement,
    pub(crate) query_log_replicas: String,
    pub(crate) history_runs_per_instance: NonZeroU32,
    pub(crate) airbyte_reader: crate::config::AirbyteReader,
    call_timeout: Duration,
    pub(crate) namespace: String,
    pub(crate) reconcile_workflow_name: String,
    /// Tenants with `tenants[].suspended` in the chart: their schedules stay paused.
    pub(crate) suspended_tenants: Arc<HashSet<uuid::Uuid>>,
}

impl Cluster {
    pub(crate) fn disabled() -> Self {
        Self {
            api: None,
            client: None,
            airbyte_namespace: String::new(),
            airbyte_placement: capacity::AirbytePlacement::default(),
            query_log_replicas: String::new(),
            history_runs_per_instance: crate::config::history_runs_default(),
            airbyte_reader: crate::config::AirbyteReader::default(),
            call_timeout: CALL_TIMEOUT,
            namespace: String::new(),
            reconcile_workflow_name: String::new(),
            suspended_tenants: Arc::default(),
        }
    }

    pub(crate) fn new(client: Client, namespace: &str) -> Self {
        let resource = ApiResource::from_gvk(&GroupVersionKind::gvk(
            "argoproj.io",
            "v1alpha1",
            "CronWorkflow",
        ));
        Self {
            client: Some(client.clone()),
            api: Some(Api::namespaced_with(client, namespace, &resource)),
            namespace: namespace.to_owned(),
            ..Self::disabled()
        }
    }

    pub(crate) fn with_reconcile_workflow(mut self, name: String) -> Self {
        self.reconcile_workflow_name = name;
        self
    }

    pub(crate) fn for_save(&self) -> Self {
        Self {
            call_timeout: SAVE_CALL_TIMEOUT,
            ..self.clone()
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.api.is_some()
    }

    pub(crate) async fn get(&self, name: &str) -> Result<Option<DynamicObject>, Error> {
        let Some(api) = &self.api else {
            return Err(Error::Disabled);
        };
        Ok(tokio::time::timeout(self.call_timeout, api.get_opt(name)).await??)
    }

    pub(crate) async fn list(&self) -> Result<Vec<DynamicObject>, Error> {
        let Some(api) = &self.api else {
            return Err(Error::Disabled);
        };
        let mut params = ListParams::default().labels(SYNC_SELECTOR).limit(PAGE_SIZE);
        let mut objects = Vec::new();
        loop {
            let page = tokio::time::timeout(self.call_timeout, api.list(&params)).await??;
            objects.extend(page.items);
            if objects.len() > MAX_OBJECTS {
                return Err(Error::Limit);
            }
            let Some(token) = page.metadata.continue_.filter(|s| !s.is_empty()) else {
                return Ok(objects);
            };
            params = params.continue_token(&token);
        }
    }

    pub(crate) async fn list_sync_jobs(&self, labels: &str) -> Result<Vec<DynamicObject>, Error> {
        let Some(api) = &self.api else {
            return Err(Error::Disabled);
        };
        let params = tenant_page(&format!("{SYNC_SELECTOR},{labels}"));
        let page = tokio::time::timeout(self.call_timeout, api.list(&params)).await??;
        whole(page)
    }

    pub(crate) async fn patch(&self, name: &str, patch: &Value) -> Result<(), Error> {
        if let Some(api) = &self.api {
            let params = PatchParams {
                field_manager: Some("insight-connectors".to_owned()),
                ..PatchParams::default()
            };
            tokio::time::timeout(
                self.call_timeout,
                api.patch(name, &params, &Patch::Merge(patch)),
            )
            .await??;
        }
        Ok(())
    }
}

pub(crate) async fn list_tenant_metadata(
    api: &Api<DynamicObject>,
    selector: &str,
    timeout: Duration,
) -> Result<Vec<ObjectMeta>, Error> {
    let page = tokio::time::timeout(timeout, api.list_metadata(&tenant_page(selector))).await??;
    Ok(whole(page)?.into_iter().map(|item| item.metadata).collect())
}

fn tenant_page(selector: &str) -> ListParams {
    ListParams::default()
        .labels(selector)
        .limit(MAX_TENANT_OBJECTS)
}

fn whole<T: Clone>(page: ObjectList<T>) -> Result<Vec<T>, Error> {
    if page
        .metadata
        .continue_
        .is_some_and(|token| !token.is_empty())
    {
        return Err(Error::Limit);
    }
    Ok(page.items)
}

impl std::fmt::Debug for Cluster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cluster")
            .field("namespace", &self.namespace)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::Error;

    #[test]
    fn a_refusal_is_for_good_only_when_a_retry_cannot_pass() {
        let api = |code| {
            let status = kube::core::Status::failure("example", "Example").with_code(code);
            Error::Api(kube::Error::Api(status.boxed()))
        };
        for (error, for_good) in [
            (api(403), true),
            (api(404), true),
            (api(422), true),
            (Error::Disabled, true),
            (api(409), false),
            (api(429), false),
            (api(500), false),
        ] {
            assert_eq!(error.refused_for_good(), for_good, "{error:?}");
        }
    }
}
