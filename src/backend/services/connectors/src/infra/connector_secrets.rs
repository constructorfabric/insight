use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::Secret;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{DeleteParams, ListParams, PostParams, Preconditions};
use kube::{Api, Client};
use tokio::sync::{Mutex, MutexGuard};

use crate::domain::connector_instances::store::{ConnectorStore, StoreError, Stored, Write};
use crate::domain::connector_instances::{ManagedBy, Revision, StoredData};
use crate::domain::connector_schedules::{Instance, Tenant};
use crate::domain::run_history::observer::kubernetes_time;

const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const LIST_DEADLINE: Duration = Duration::from_secs(10);
const PAGE_SIZE: u32 = 100;
const MAX_PAGES: usize = 20;
const MAX_SECRETS: usize = 1_000;
const FIELD_MANAGER: &str = "insight-connectors";

const PART_OF: &str = "app.kubernetes.io/part-of";
const PART_OF_INSIGHT: &str = "insight";
const TENANT: &str = "insight.cyberfabric.com/tenant";
const CONNECTOR: &str = "insight.cyberfabric.com/connector";
const SOURCE_ID: &str = "insight.cyberfabric.com/source-id";
const DISPLAY_NAME: &str = "insight.cyberfabric.com/display-name";
const CREATED_BY: &str = "insight.cyberfabric.com/created-by";
const UPDATED_BY: &str = "insight.cyberfabric.com/updated-by";
const UPDATED_AT: &str = "insight.cyberfabric.com/updated-at";
// INVARIANT: reconcile reads a Secret with no or an empty source-id annotation
// as `main` (`extract_secret_loop.DEFAULT_SOURCE_ID`).
const DEFAULT_SOURCE_ID: &str = "main";

#[derive(Debug)]
pub(crate) struct KubernetesStore {
    api: Api<Secret>,
    names: Mutex<()>,
}

impl KubernetesStore {
    pub(crate) fn new(client: Client, namespace: &str) -> Self {
        Self {
            api: Api::namespaced(client, namespace),
            names: Mutex::new(()),
        }
    }

    async fn list_pages(&self, tenant: Tenant) -> Result<Vec<Stored>, StoreError> {
        let label = tenant.to_string();
        let mut params = connector_secrets(tenant).limit(PAGE_SIZE);
        let mut instances = Vec::new();
        let mut fetched = 0;
        for _ in 0..MAX_PAGES {
            let page = call(self.api.list(&params)).await?;
            fetched += page.items.len();
            if fetched > MAX_SECRETS {
                return Err(StoreError::Refused(
                    "the tenant has too many connector Secrets".into(),
                ));
            }
            instances.extend(
                page.items
                    .into_iter()
                    .filter_map(|secret| stored(&label, secret)),
            );
            let Some(token) = page.metadata.continue_.filter(|token| !token.is_empty()) else {
                return Ok(instances);
            };
            params = params.continue_token(&token);
        }
        Err(StoreError::Unavailable(
            "the connector Secret list has too many pages".into(),
        ))
    }
}

// INVARIANT: one name for each tenant and source id, so Kubernetes refuses a
// second instance with them in one atomic create.
fn secret_name(tenant: Tenant, instance: &Instance) -> String {
    format!("insight-c-{tenant}-{}", instance.source_id())
}

pub(crate) fn secret(write: &Write<'_>) -> Secret {
    let labels = BTreeMap::from([
        (PART_OF.to_owned(), PART_OF_INSIGHT.to_owned()),
        (TENANT.to_owned(), write.tenant.to_string()),
        (ManagedBy::LABEL.to_owned(), ManagedBy::API_LABEL.to_owned()),
    ]);
    let annotations = BTreeMap::from([
        (CONNECTOR.to_owned(), write.instance.connector().to_owned()),
        (SOURCE_ID.to_owned(), write.instance.source_id().to_owned()),
        (
            DISPLAY_NAME.to_owned(),
            write.display_name.as_str().to_owned(),
        ),
        (CREATED_BY.to_owned(), write.created_by.to_owned()),
        (UPDATED_BY.to_owned(), write.author.to_owned()),
        (
            UPDATED_AT.to_owned(),
            write.at.to_rfc3339_opts(SecondsFormat::Secs, true),
        ),
    ]);
    let data = write
        .data
        .entries()
        .iter()
        .map(|(key, value)| (key.clone(), ByteString(value.clone())))
        .collect();
    Secret {
        metadata: ObjectMeta {
            name: Some(secret_name(write.tenant, write.instance)),
            labels: Some(labels),
            annotations: Some(annotations),
            ..ObjectMeta::default()
        },
        type_: Some("Opaque".to_owned()),
        data: Some(data),
        ..Secret::default()
    }
}

// INVARIANT: the selector asks for one tenant; this check refuses anything else the server returns.
fn of_tenant(tenant: &str, metadata: &ObjectMeta) -> bool {
    metadata
        .labels
        .as_ref()
        .and_then(|labels| labels.get(TENANT))
        .is_some_and(|label| label == tenant)
}

fn stored(tenant: &str, secret: Secret) -> Option<Stored> {
    if !of_tenant(tenant, &secret.metadata) {
        return None;
    }
    let metadata = secret.metadata;
    let labels = metadata.labels.unwrap_or_default();
    let annotations = metadata.annotations.unwrap_or_default();
    let source_id = annotations
        .get(SOURCE_ID)
        .map(String::as_str)
        .filter(|id| !id.is_empty())
        .unwrap_or(DEFAULT_SOURCE_ID);
    let Ok(instance) = Instance::parse(annotations.get(CONNECTOR)?, source_id) else {
        tracing::warn!(
            secret = metadata.name.as_deref().unwrap_or_default(),
            "Connector Secret names no valid instance. The instance list leaves it out."
        );
        return None;
    };
    let managed_by = match labels.get(ManagedBy::LABEL).map(String::as_str) {
        Some(ManagedBy::API_LABEL) => ManagedBy::ConnectorsApi,
        _ => ManagedBy::Operator,
    };
    let data = secret
        .data
        .unwrap_or_default()
        .into_iter()
        .map(|(key, ByteString(bytes))| (key, bytes))
        .collect();
    Some(Stored {
        name: metadata.name?,
        display_name: annotations
            .get(DISPLAY_NAME)
            .cloned()
            .unwrap_or_else(|| source_id.to_owned()),
        instance,
        managed_by,
        data: StoredData::new(data),
        revision: Revision::new(metadata.resource_version?),
        created_by: annotations.get(CREATED_BY).cloned(),
        created_at: metadata
            .creation_timestamp
            .as_ref()
            .and_then(kubernetes_time),
        updated_by: annotations.get(UPDATED_BY).cloned(),
        updated_at: annotations
            .get(UPDATED_AT)
            .and_then(|stamp| DateTime::parse_from_rfc3339(stamp).ok())
            .map(|stamp| stamp.with_timezone(&Utc)),
    })
}

fn post_params() -> PostParams {
    PostParams {
        field_manager: Some(FIELD_MANAGER.to_owned()),
        ..PostParams::default()
    }
}

async fn call<T>(
    request: impl std::future::Future<Output = Result<T, kube::Error>>,
) -> Result<T, StoreError> {
    match tokio::time::timeout(CALL_TIMEOUT, request).await {
        Err(elapsed) => Err(StoreError::Unavailable(elapsed.into())),
        Ok(Err(error)) => Err(store_error(error)),
        Ok(Ok(value)) => Ok(value),
    }
}

fn store_error(error: kube::Error) -> StoreError {
    match error {
        kube::Error::Api(status) => match status.code {
            404 => StoreError::NotFound,
            409 if status.reason == "AlreadyExists" => StoreError::NameInUse,
            409 => StoreError::Stale,
            code => {
                tracing::warn!(
                    code,
                    reason = %status.reason,
                    "Kubernetes refused a request for a connector Secret."
                );
                if code == 429 || (500..600).contains(&code) {
                    StoreError::Unavailable(status)
                } else {
                    StoreError::Refused(status)
                }
            }
        },
        kube::Error::HyperError(_) | kube::Error::Service(_) => {
            StoreError::Unavailable(error.into())
        }
        other => StoreError::Refused(other.into()),
    }
}

fn connector_secrets(tenant: Tenant) -> ListParams {
    ListParams::default().labels(&format!("{PART_OF}={PART_OF_INSIGHT},{TENANT}={tenant}"))
}

fn readable(tenant: Tenant, secret: Secret) -> Result<Stored, StoreError> {
    stored(&tenant.to_string(), secret)
        .ok_or_else(|| StoreError::Unavailable("the written connector Secret is unreadable".into()))
}

fn instance_of(stored: &Stored, instance: &Instance) -> bool {
    stored
        .instance
        .matches(instance.connector(), instance.source_id())
}

impl KubernetesStore {
    async fn named(&self, tenant: Tenant, name: &str) -> Result<Option<Secret>, StoreError> {
        // INVARIANT: the Role grants list but not get on connector Secrets.
        let named = connector_secrets(tenant).fields(&format!("metadata.name={name}"));
        let label = tenant.to_string();
        Ok(call(self.api.list(&named))
            .await?
            .items
            .into_iter()
            .find(|secret| of_tenant(&label, &secret.metadata)))
    }
}

#[async_trait]
impl ConnectorStore for KubernetesStore {
    // INVARIANT: a lock of this process is enough, because the chart runs exactly one replica and
    // stops it before it starts the next one.
    // shortcut: a create that the caller or the timeout ends can still reach Kubernetes after the
    // lock is free, take a claim object in the cluster when that must not make a second name.
    async fn hold_names(&self) -> Result<MutexGuard<'_, ()>, StoreError> {
        tokio::time::timeout(CALL_TIMEOUT, self.names.lock())
            .await
            .map_err(|elapsed| StoreError::Unavailable(elapsed.into()))
    }

    async fn list(&self, tenant: Tenant) -> Result<Vec<Stored>, StoreError> {
        tokio::time::timeout(LIST_DEADLINE, self.list_pages(tenant))
            .await
            .map_err(|elapsed| StoreError::Unavailable(elapsed.into()))?
    }

    async fn get(&self, tenant: Tenant, instance: &Instance) -> Result<Option<Stored>, StoreError> {
        let label = tenant.to_string();
        let named = self.named(tenant, &secret_name(tenant, instance)).await?;
        let found = named
            .and_then(|secret| stored(&label, secret))
            .filter(|stored| instance_of(stored, instance));
        if found.is_some() {
            return Ok(found);
        }
        // INVARIANT: an operator Secret of another name shape has no name to ask for.
        let listed = self.list(tenant).await?;
        Ok(listed
            .into_iter()
            .find(|stored| instance_of(stored, instance)))
    }

    async fn create(&self, write: &Write<'_>) -> Result<Stored, StoreError> {
        let created = call(self.api.create(&post_params(), &secret(write))).await?;
        readable(write.tenant, created)
    }

    async fn update(
        &self,
        name: &str,
        write: &Write<'_>,
        revision: &Revision,
    ) -> Result<Stored, StoreError> {
        let current = self
            .named(write.tenant, name)
            .await?
            .ok_or(StoreError::NotFound)?;
        if current.metadata.resource_version.as_deref() != Some(revision.as_str()) {
            return Err(StoreError::Stale);
        }
        let ours = secret(write);
        let mut metadata = current.metadata;
        metadata
            .labels
            .get_or_insert_default()
            .extend(ours.metadata.labels.unwrap_or_default());
        metadata
            .annotations
            .get_or_insert_default()
            .extend(ours.metadata.annotations.unwrap_or_default());
        let object = Secret { metadata, ..ours };
        let replaced = call(self.api.replace(name, &post_params(), &object)).await?;
        readable(write.tenant, replaced)
    }

    async fn delete(&self, name: &str, revision: &Revision) -> Result<(), StoreError> {
        let params = DeleteParams {
            preconditions: Some(Preconditions {
                resource_version: Some(revision.as_str().to_owned()),
                uid: None,
            }),
            ..DeleteParams::default()
        };
        call(self.api.delete(name, &params)).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
