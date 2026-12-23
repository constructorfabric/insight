use std::time::Duration;

use chrono::{TimeZone, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{CALL_TIMEOUT, LIST_DEADLINE, MAX_PAGES, MAX_SECRETS, secret};
use crate::domain::connector_catalog::load;
use crate::domain::connector_instances::store::{ConnectorStore, StoreError, Write};
use crate::domain::connector_instances::{DisplayName, Fields, ManagedBy, SecretData};
use crate::domain::connector_schedules::{Instance, Tenant};
use crate::infra::instance_stub::InstanceStub;

type R = Result<(), Box<dyn std::error::Error>>;

const AUTHOR: &str = "00000000-0000-4000-8000-000000000001";

fn tenant(id: u128) -> Result<Tenant, &'static str> {
    Tenant::parse(Uuid::from_u128(id)).ok_or("tenant")
}

fn github_data() -> Result<SecretData, Box<dyn std::error::Error>> {
    let catalog = load(false)?;
    let entry = catalog.entry("github").ok_or("github")?;
    let form = json!({
        "github_token": "example-github-token",
        "github_organizations": ["example-org"],
        "github_start_date": "2026-01-15",
    });
    let form = form.as_object().ok_or("form")?;
    Ok(Fields::validate(entry, form)
        .map_err(|v| format!("{v:?}"))?
        .encode())
}

async fn write(
    store: &dyn ConnectorStore,
    tenant: Tenant,
    instance: &Instance,
    data: &SecretData,
) -> Result<crate::domain::connector_instances::store::Stored, StoreError> {
    let display_name = DisplayName::parse("Example").ok_or(StoreError::NotFound)?;
    store
        .create(&Write {
            tenant,
            instance,
            display_name: &display_name,
            data,
            created_by: AUTHOR,
            author: AUTHOR,
            at: Utc::now(),
        })
        .await
}

#[tokio::test]
async fn a_stored_instance_is_found_only_in_its_own_tenant() -> R {
    let stub = InstanceStub::start().await?;
    let store = stub.store();
    let instance = Instance::parse("github", "github-example")?;
    let (owner, other) = (tenant(1)?, tenant(2)?);

    let created = write(&store, owner, &instance, &github_data()?).await?;

    assert_eq!(created.managed_by, ManagedBy::ConnectorsApi);
    assert_eq!(store.list(owner).await?.len(), 1);
    assert!(store.list(other).await?.is_empty());
    assert!(store.get(other, &instance).await?.is_none());
    assert!(store.get(owner, &instance).await?.is_some());
    Ok(())
}

#[tokio::test]
async fn a_second_secret_of_one_tenant_and_source_id_is_refused_and_changes_nothing() -> R {
    let stub = InstanceStub::start().await?;
    let store = stub.store();
    let first = Instance::parse("github", "example")?;
    let created = write(&store, tenant(1)?, &first, &github_data()?).await?;

    let mut refused = Vec::new();
    for connector in ["github", "jira"] {
        let second = Instance::parse(connector, "example")?;
        let again = write(&store, tenant(1)?, &second, &github_data()?).await;
        if !matches!(again, Err(StoreError::NameInUse)) {
            refused.push(format!("{connector}: {again:?}"));
        }
    }
    let other_tenant = write(&store, tenant(2)?, &first, &github_data()?).await;

    assert!(refused.is_empty(), "{refused:?}");
    assert!(other_tenant.is_ok(), "{other_tenant:?}");
    let listed = store.list(tenant(1)?).await?;
    assert_eq!(listed.len(), 1);
    assert!(listed[0].instance.matches("github", "example"));
    assert_eq!(listed[0].revision, created.revision);
    Ok(())
}

#[test]
fn secret_names_match_the_vectors_reconcile_shares() -> R {
    #[derive(Debug, Deserialize)]
    struct Vector {
        case: String,
        tenant: String,
        connector: String,
        source_id: String,
        secret: String,
    }
    let vectors: Vec<Vector> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../ingestion/reconcile-connectors/testdata/secret-names.json"
    )))?;
    assert!(!vectors.is_empty());
    for vector in vectors {
        let tenant = Tenant::parse_label(&vector.tenant).ok_or("tenant")?;
        let instance = Instance::parse(&vector.connector, &vector.source_id)?;

        let name = super::secret_name(tenant, &instance);

        assert_eq!(name, vector.secret, "{}", vector.case);
        assert!(name.len() <= 253, "{}", vector.case);
    }
    Ok(())
}

#[tokio::test]
async fn a_secret_of_another_name_shape_is_changed_and_deleted_by_its_labels() -> R {
    let stub = InstanceStub::start().await?;
    let owner = tenant(1)?;
    stub.put_secret(json!({
        "apiVersion": "v1", "kind": "Secret",
        "metadata": {
            "name": "insight-c-example-earlier-shape",
            "labels": {
                "app.kubernetes.io/part-of": "insight",
                "insight.cyberfabric.com/tenant": owner.to_string(),
                "insight.cyberfabric.com/managed-by": "connectors-api"
            },
            "annotations": {
                "insight.cyberfabric.com/connector": "github",
                "insight.cyberfabric.com/source-id": "github-example"
            }
        },
        "data": {}
    }))
    .await;
    let store = stub.store();
    let instance = Instance::parse("github", "github-example")?;
    let stored = store.get(owner, &instance).await?.ok_or("stored")?;
    let display_name = DisplayName::parse("Renamed").ok_or("display name")?;
    let data = github_data()?;

    let change = Write {
        tenant: owner,
        instance: &instance,
        display_name: &display_name,
        data: &data,
        created_by: AUTHOR,
        author: AUTHOR,
        at: Utc::now(),
    };

    let changed = store
        .update(&stored.name, &change, &stored.revision)
        .await?;
    let names: Vec<Value> = stub
        .secrets()
        .await
        .iter()
        .map(|secret| secret["metadata"]["name"].clone())
        .collect();
    store.delete(&changed.name, &changed.revision).await?;

    assert_eq!(changed.display_name, "Renamed");
    assert_eq!(names, [json!("insight-c-example-earlier-shape")]);
    assert!(stub.secrets().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_change_keeps_the_metadata_that_the_service_does_not_write() -> R {
    let stub = InstanceStub::start().await?;
    let owner = tenant(1)?;
    let owner_references = json!([{
        "apiVersion": "v1", "kind": "ConfigMap", "name": "example-owner",
        "uid": "00000000-0000-4000-8000-0000000000aa"
    }]);
    stub.put_secret(json!({
        "apiVersion": "v1", "kind": "Secret",
        "metadata": {
            "name": format!("insight-c-{owner}-github-example"),
            "labels": {
                "app.kubernetes.io/part-of": "insight",
                "insight.cyberfabric.com/tenant": owner.to_string(),
                "insight.cyberfabric.com/managed-by": "connectors-api",
                "example.com/team": "example-team"
            },
            "annotations": {
                "insight.cyberfabric.com/connector": "github",
                "insight.cyberfabric.com/source-id": "github-example",
                "insight.cyberfabric.com/display-name": "Example",
                "example.com/note": "example-note"
            },
            "ownerReferences": owner_references,
            "finalizers": ["example.com/hold"]
        },
        "data": {}
    }))
    .await;
    let store = stub.store();
    let instance = Instance::parse("github", "github-example")?;
    let stored = store.get(owner, &instance).await?.ok_or("stored")?;
    let display_name = DisplayName::parse("Renamed").ok_or("display name")?;
    let data = github_data()?;
    let change = Write {
        tenant: owner,
        instance: &instance,
        display_name: &display_name,
        data: &data,
        created_by: AUTHOR,
        author: AUTHOR,
        at: Utc::now(),
    };

    store
        .update(&stored.name, &change, &stored.revision)
        .await?;

    let metadata = &stub.secrets().await[0]["metadata"];
    assert_eq!(metadata["labels"]["example.com/team"], "example-team");
    assert_eq!(metadata["annotations"]["example.com/note"], "example-note");
    assert_eq!(
        metadata["annotations"]["insight.cyberfabric.com/display-name"],
        "Renamed"
    );
    assert_eq!(metadata["ownerReferences"], owner_references);
    assert_eq!(metadata["finalizers"], json!(["example.com/hold"]));
    Ok(())
}

#[tokio::test]
async fn a_change_for_another_tenant_does_not_find_the_secret() -> R {
    let stub = InstanceStub::start().await?;
    let store = stub.store();
    let instance = Instance::parse("github", "github-example")?;
    let data = github_data()?;
    let created = write(&store, tenant(1)?, &instance, &data).await?;
    let display_name = DisplayName::parse("Renamed").ok_or("display name")?;
    let change = Write {
        tenant: tenant(2)?,
        instance: &instance,
        display_name: &display_name,
        data: &data,
        created_by: AUTHOR,
        author: AUTHOR,
        at: Utc::now(),
    };

    let changed = store
        .update(&created.name, &change, &created.revision)
        .await;

    assert!(matches!(changed, Err(StoreError::NotFound)), "{changed:?}");
    let metadata = &stub.secrets().await[0]["metadata"];
    assert_eq!(metadata["resourceVersion"], created.revision.as_str());
    let served: Vec<String> = stub
        .list_calls()
        .await
        .into_iter()
        .flat_map(|call| call.served)
        .collect();
    assert!(served.is_empty(), "{served:?}");
    Ok(())
}

#[tokio::test]
async fn a_list_names_the_tenant_in_its_selector() -> R {
    let stub = InstanceStub::start().await?;
    let owner = tenant(1)?;

    stub.store().list(owner).await?;

    let selectors: Vec<String> = stub
        .list_calls()
        .await
        .into_iter()
        .map(|call| call.selector)
        .collect();
    let expected =
        format!("app.kubernetes.io/part-of=insight,insight.cyberfabric.com/tenant={owner}");
    assert_eq!(selectors, [expected]);
    Ok(())
}

#[tokio::test]
async fn a_secret_of_another_tenant_is_neither_listed_nor_read() -> R {
    let stub = InstanceStub::start().await?;
    let store = stub.store();
    let instance = Instance::parse("github", "github-example")?;
    let data = github_data()?;
    let (owner, other) = (tenant(1)?, tenant(2)?);
    let own = write(&store, owner, &instance, &data).await?;
    let foreign = write(&store, other, &instance, &data).await?;

    let listed = store.list(owner).await?;

    let listed: Vec<&str> = listed.iter().map(|stored| stored.name.as_str()).collect();
    assert_eq!(listed, [own.name.as_str()]);
    let served: Vec<String> = stub
        .list_calls()
        .await
        .into_iter()
        .flat_map(|call| call.served)
        .collect();
    assert_eq!(served, [own.name.as_str()], "{} was read", foreign.name);
    Ok(())
}

#[tokio::test]
async fn a_secret_of_another_tenant_that_the_server_returns_anyway_is_not_listed() -> R {
    let stub = InstanceStub::start().await?;
    let store = stub.store();
    let instance = Instance::parse("github", "github-example")?;
    let data = github_data()?;
    let (owner, other) = (tenant(1)?, tenant(2)?);
    let own = write(&store, owner, &instance, &data).await?;
    let foreign = write(&store, other, &instance, &data).await?;
    stub.ignore_label_selector().await;
    let display_name = DisplayName::parse("Renamed").ok_or("display name")?;
    let change = Write {
        tenant: owner,
        instance: &instance,
        display_name: &display_name,
        data: &data,
        created_by: AUTHOR,
        author: AUTHOR,
        at: Utc::now(),
    };

    let listed = store.list(owner).await?;
    let changed = store
        .update(&foreign.name, &change, &foreign.revision)
        .await;

    let listed: Vec<&str> = listed.iter().map(|stored| stored.name.as_str()).collect();
    assert_eq!(listed, [own.name.as_str()]);
    assert!(matches!(changed, Err(StoreError::NotFound)), "{changed:?}");
    let unchanged = stub
        .secrets()
        .await
        .into_iter()
        .any(|secret| secret["metadata"]["resourceVersion"] == foreign.revision.as_str());
    assert!(unchanged, "{} was changed", foreign.name);
    Ok(())
}

#[tokio::test]
async fn a_tenant_label_in_another_spelling_is_not_listed() -> R {
    let stub = InstanceStub::start().await?;
    let owner = tenant(0xab)?;
    stub.put_secret(json!({
        "apiVersion": "v1", "kind": "Secret",
        "metadata": {
            "name": format!("insight-c-{owner}-github-example"),
            "labels": {
                "app.kubernetes.io/part-of": "insight",
                "insight.cyberfabric.com/tenant": owner.to_string().to_uppercase()
            },
            "annotations": {
                "insight.cyberfabric.com/connector": "github",
                "insight.cyberfabric.com/source-id": "github-example"
            }
        },
        "data": {}
    }))
    .await;

    let listed = stub.store().list(owner).await?;

    assert!(listed.is_empty(), "{listed:?}");
    Ok(())
}

#[tokio::test]
async fn a_tenant_with_more_secrets_than_the_cap_is_refused_even_when_none_is_an_instance() -> R {
    let stub = InstanceStub::start().await?;
    let owner = tenant(1)?;
    for n in 0..=MAX_SECRETS {
        stub.put_secret(json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {
                "name": format!("insight-c-{owner}-unannotated-{n}"),
                "labels": {
                    "app.kubernetes.io/part-of": "insight",
                    "insight.cyberfabric.com/tenant": owner.to_string()
                }
            },
            "data": {}
        }))
        .await;
    }

    let listed = stub.store().list(owner).await;

    assert!(matches!(listed, Err(StoreError::Refused(_))), "{listed:?}");
    Ok(())
}

#[tokio::test]
async fn only_a_kubernetes_answer_that_can_pass_on_a_retry_counts_as_unavailable() -> R {
    let owner = tenant(1)?;
    let instance = Instance::parse("github", "example")?;
    for (code, reason, retryable) in [
        (403, "Forbidden", false),
        (422, "Invalid", false),
        (400, "BadRequest", false),
        (500, "InternalError", true),
        (502, "BadGateway", true),
    ] {
        let stub = InstanceStub::start().await?;
        stub.refuse_secret_writes(code, reason).await;

        let created = write(&stub.store(), owner, &instance, &github_data()?).await;

        let unavailable = matches!(created, Err(StoreError::Unavailable(_)));
        let refused = matches!(created, Err(StoreError::Refused(_)));
        assert_eq!(
            (unavailable, refused),
            (retryable, !retryable),
            "should map {code}: {created:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_list_of_endless_empty_pages_is_refused_at_the_page_limit() -> R {
    let stub = InstanceStub::start().await?;
    stub.serve_endless_empty_pages(Duration::ZERO).await;

    let listed = tokio::time::timeout(LIST_DEADLINE, stub.store().list(tenant(1)?)).await?;

    assert!(
        matches!(listed, Err(StoreError::Unavailable(_))),
        "{listed:?}"
    );
    assert_eq!(stub.list_calls().await.len(), MAX_PAGES);
    Ok(())
}

#[tokio::test]
async fn a_list_of_slow_pages_is_refused_at_the_deadline() -> R {
    let stub = InstanceStub::start().await?;
    stub.serve_endless_empty_pages(CALL_TIMEOUT / 2).await;

    let listed =
        tokio::time::timeout(LIST_DEADLINE + CALL_TIMEOUT, stub.store().list(tenant(1)?)).await?;

    assert!(
        matches!(listed, Err(StoreError::Unavailable(_))),
        "{listed:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_change_writes_the_managed_by_label_of_the_service() -> R {
    let stub = InstanceStub::start().await?;
    let owner = tenant(1)?;
    stub.put_secret(json!({
        "apiVersion": "v1", "kind": "Secret",
        "metadata": {
            "name": format!("insight-c-{owner}-github-example"),
            "labels": {
                "app.kubernetes.io/part-of": "insight",
                "insight.cyberfabric.com/tenant": owner.to_string(),
                "insight.cyberfabric.com/managed-by": "example-tool"
            },
            "annotations": {
                "insight.cyberfabric.com/connector": "github",
                "insight.cyberfabric.com/source-id": "github-example"
            }
        },
        "data": {}
    }))
    .await;
    let store = stub.store();
    let instance = Instance::parse("github", "github-example")?;
    let stored = store.get(owner, &instance).await?.ok_or("stored")?;
    let display_name = DisplayName::parse("Renamed").ok_or("display name")?;
    let data = github_data()?;
    let change = Write {
        tenant: owner,
        instance: &instance,
        display_name: &display_name,
        data: &data,
        created_by: AUTHOR,
        author: AUTHOR,
        at: Utc::now(),
    };

    store
        .update(&stored.name, &change, &stored.revision)
        .await?;

    let labels = &stub.secrets().await[0]["metadata"]["labels"];
    assert_eq!(
        labels["insight.cyberfabric.com/managed-by"],
        "connectors-api"
    );
    Ok(())
}

#[tokio::test]
async fn a_change_or_a_delete_needs_the_current_revision() -> R {
    let stub = InstanceStub::start().await?;
    let store = stub.store();
    let instance = Instance::parse("github", "github-example")?;
    let owner = tenant(1)?;
    let data = github_data()?;
    let created = write(&store, owner, &instance, &data).await?;
    let display_name = DisplayName::parse("Renamed").ok_or("display name")?;
    let change = Write {
        tenant: owner,
        instance: &instance,
        display_name: &display_name,
        data: &data,
        created_by: AUTHOR,
        author: AUTHOR,
        at: Utc::now(),
    };

    let changed = store
        .update(&created.name, &change, &created.revision)
        .await?;
    let stale_change = store
        .update(&created.name, &change, &created.revision)
        .await;
    let stale_delete = store.delete(&created.name, &created.revision).await;
    store.delete(&changed.name, &changed.revision).await?;

    assert_eq!(changed.display_name, "Renamed");
    assert_ne!(changed.revision, created.revision);
    assert!(
        matches!(stale_change, Err(StoreError::Stale)),
        "{stale_change:?}"
    );
    assert!(
        matches!(stale_delete, Err(StoreError::Stale)),
        "{stale_delete:?}"
    );
    assert!(stub.secrets().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_secret_that_the_service_did_not_write_is_an_operator_instance() -> R {
    let stub = InstanceStub::start().await?;
    let owner = tenant(1)?;
    stub.put_secret(json!({
        "apiVersion": "v1", "kind": "Secret",
        "metadata": {
            "name": "insight-jira-main",
            "labels": {"app.kubernetes.io/part-of": "insight", "insight.cyberfabric.com/tenant": owner.to_string()},
            "annotations": {"insight.cyberfabric.com/connector": "jira"}
        },
        "data": {}
    }))
    .await;

    let listed = stub.store().list(owner).await?;

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].managed_by, ManagedBy::Operator);
    assert!(listed[0].instance.matches("jira", "main"));
    Ok(())
}

#[derive(Debug, Deserialize)]
struct Vector {
    case: String,
    tenant: String,
    connector: String,
    source_id: String,
    fields: Option<Map<String, Value>>,
    secret: Value,
}

fn vectors() -> serde_json::Result<Vec<Vector>> {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../ingestion/reconcile-connectors/testdata/connector-secrets.json"
    )))
}

fn subset(expected: &Value, actual: &Value) -> bool {
    expected.as_object().is_some_and(|expected| {
        expected
            .iter()
            .all(|(key, value)| actual.get(key) == Some(value))
    })
}

#[test]
fn the_service_writes_the_secrets_of_the_shared_vectors() -> R {
    let catalog = load(false)?;
    for vector in vectors()? {
        let Some(fields) = &vector.fields else {
            continue;
        };
        let entry = catalog
            .entry(&vector.connector)
            .ok_or(vector.case.clone())?;
        let data = Fields::validate(entry, fields)
            .map_err(|violations| format!("{}: {violations:?}", vector.case))?
            .encode();
        let tenant = Tenant::parse_label(&vector.tenant).ok_or("tenant")?;
        let instance = Instance::parse(&vector.connector, &vector.source_id)?;
        let display_name = DisplayName::parse("Example").ok_or("display name")?;

        let written = serde_json::to_value(secret(&Write {
            tenant,
            instance: &instance,
            display_name: &display_name,
            data: &data,
            created_by: "00000000-0000-4000-8000-000000000001",
            author: "00000000-0000-4000-8000-000000000001",
            at: Utc
                .with_ymd_and_hms(2026, 12, 16, 10, 0, 0)
                .single()
                .ok_or("time")?,
        }))?;

        let expected = &vector.secret;
        assert_eq!(written["data"], expected["data"], "{}", vector.case);
        assert_eq!(written["type"], expected["type"], "{}", vector.case);
        assert_eq!(
            written["metadata"]["name"], expected["metadata"]["name"],
            "{}",
            vector.case
        );
        for part in ["labels", "annotations"] {
            assert!(
                subset(&expected["metadata"][part], &written["metadata"][part]),
                "{}: {part} {}",
                vector.case,
                written["metadata"][part]
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_get_asks_for_the_name_of_the_instance_in_its_tenant_before_it_lists_the_tenant() -> R {
    let owner = tenant(1)?;
    let api_shape = Instance::parse("github", "github-example")?;
    let earlier_shape = Instance::parse("github", "github-earlier")?;
    let tenant_selector =
        format!("app.kubernetes.io/part-of=insight,insight.cyberfabric.com/tenant={owner}");
    for (instance, earlier, asked) in [
        (
            &api_shape,
            false,
            vec![Some(
                "metadata.name=insight-c-00000000-0000-0000-0000-000000000001-github-example",
            )],
        ),
        (
            &earlier_shape,
            true,
            vec![
                Some("metadata.name=insight-c-00000000-0000-0000-0000-000000000001-github-earlier"),
                None,
            ],
        ),
    ] {
        let stub = InstanceStub::start().await?;
        let store = stub.store();
        if earlier {
            stub.put_secret(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": {
                    "name": "insight-c-example-earlier-shape",
                    "labels": {
                        "app.kubernetes.io/part-of": "insight",
                        "insight.cyberfabric.com/tenant": owner.to_string()
                    },
                    "annotations": {
                        "insight.cyberfabric.com/connector": "github",
                        "insight.cyberfabric.com/source-id": "github-earlier"
                    }
                },
                "data": {}
            }))
            .await;
        } else {
            write(&store, owner, instance, &github_data()?).await?;
        }

        let found = store.get(owner, instance).await?;

        assert!(found.is_some(), "{instance:?}");
        let calls = stub.list_calls().await;
        let fields: Vec<Option<&str>> = calls.iter().map(|call| call.fields.as_deref()).collect();
        assert_eq!(fields, asked, "{instance:?}");
        assert!(
            calls.iter().all(|call| call.selector == tenant_selector),
            "{calls:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn the_service_lists_the_instance_of_each_shared_vector() -> R {
    for vector in vectors()? {
        let stub = InstanceStub::start().await?;
        let tenant = Tenant::parse_label(&vector.tenant).ok_or("tenant")?;
        stub.put_secret(vector.secret).await;

        let listed = stub.store().list(tenant).await?;

        assert_eq!(listed.len(), 1, "{}", vector.case);
        assert!(
            listed[0]
                .instance
                .matches(&vector.connector, &vector.source_id),
            "{}: {:?}",
            vector.case,
            listed[0].instance
        );
    }
    Ok(())
}
