use std::panic::AssertUnwindSafe;

use axum::Router;
use axum::http::StatusCode;
use futures::FutureExt as _;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use super::{
    ADMIN_ROLE_ID, app_with_identity, app_with_identity_and_ch, body_json, connect_or_skip,
    create_identity_journal, get, json_req, spawn_identity_me,
};
use crate::domain::metric_crud::fetch_custom_metric;
use crate::live_clickhouse::{Observation, URL_VAR, client_or_skip, create_observation_table};

const USAGE_EVENTS_MIGRATION: &str =
    include_str!("../../../../../../ingestion/scripts/migrations/20260816000000_usage-events.sql");

const QUOTA_QUERIES: u32 = 4;

type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn admin_app(db: &DatabaseConnection, tenant: Uuid) -> R<Router> {
    let identity = spawn_identity_me(&[ADMIN_ROLE_ID]).await?;
    Ok(app_with_identity(db.clone(), tenant, identity))
}

async fn admin_app_on(
    db: &DatabaseConnection,
    tenant: Uuid,
    ch: &insight_clickhouse::Client,
) -> R<Router> {
    let identity = spawn_identity_me(&[ADMIN_ROLE_ID]).await?;
    Ok(app_with_identity_and_ch(
        db.clone(),
        tenant,
        identity,
        ch.clone(),
    ))
}

async fn read(app: Router, uri: &str) -> R<(StatusCode, Value)> {
    let resp = app.oneshot(get(uri)?).await?;
    let status = resp.status();
    Ok((status, body_json(resp).await.unwrap_or(Value::Null)))
}

async fn feedback_messages(db: &DatabaseConnection, tenant: Uuid) -> R<Vec<Value>> {
    let (status, body) = read(admin_app(db, tenant).await?, "/v1/feedback").await?;
    assert_eq!(status, StatusCode::OK, "tenant {tenant} lists feedback");
    let items = body["items"].as_array().cloned().unwrap_or_default();
    Ok(items.iter().map(|item| item["message"].clone()).collect())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn another_tenants_admin_lists_none_of_this_tenants_feedback() -> R {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let sent = admin_app(&db, tenant_a)
        .await?
        .oneshot(json_req(
            "POST",
            "/v1/feedback",
            &json!({ "message": "tenant A feedback", "path": "/people" }),
        )?)
        .await?;
    assert_eq!(
        sent.status(),
        StatusCode::NO_CONTENT,
        "seed tenant A's feedback"
    );

    assert!(
        feedback_messages(&db, tenant_b).await?.is_empty(),
        "the same person as admin of tenant B lists none of tenant A's feedback"
    );
    assert_eq!(
        feedback_messages(&db, tenant_a).await?,
        vec![json!("tenant A feedback")],
        "tenant A keeps its feedback"
    );
    Ok(())
}

async fn a_person_product_metric_key(db: &DatabaseConnection) -> R<String> {
    crate::domain::metric_definitions::reconcile_builtin_definitions(db).await?;
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT metric_key FROM metric_definitions \
             WHERE insight_tenant_id IS NULL AND entity_type = 'person' \
             ORDER BY metric_key LIMIT 1",
        ))
        .await?
        .ok_or("no seeded product definitions")?;
    Ok(row.try_get::<String>("", "metric_key")?)
}

async fn insert_override(
    db: &DatabaseConnection,
    tenant: Uuid,
    metric_key: &str,
    label: &str,
) -> R {
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO metric_definitions \
            (id, insight_tenant_id, metric_key, label, format, direction, entity_type, computation_type, origin) \
         VALUES (?, ?, ?, ?, 'integer', 'higher_is_better', 'person', 'sum', 'custom')",
        [
            sea_orm::Value::Bytes(Some(Uuid::now_v7().as_bytes().to_vec())),
            sea_orm::Value::Bytes(Some(tenant.as_bytes().to_vec())),
            sea_orm::Value::from(metric_key),
            sea_orm::Value::from(label),
        ],
    ))
    .await?;
    Ok(())
}

async fn listed_label(db: &DatabaseConnection, tenant: Uuid, metric_key: &str) -> R<Value> {
    let (status, body) = read(admin_app(db, tenant).await?, "/v1/metric-definitions").await?;
    assert_eq!(status, StatusCode::OK, "tenant {tenant} lists definitions");
    let metrics = body["metrics"].as_array().cloned().unwrap_or_default();
    let row = metrics
        .iter()
        .find(|metric| metric["metric_key"] == metric_key)
        .ok_or_else(|| format!("tenant {tenant} lists {metric_key}"))?;
    Ok(row["label"].clone())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn another_tenant_neither_reads_nor_removes_this_tenants_definition_override() -> R {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let metric_key = a_person_product_metric_key(&db).await?;
    let label = format!("override-{}", tenant_a.simple());
    insert_override(&db, tenant_a, &metric_key, &label).await?;

    assert_ne!(
        listed_label(&db, tenant_b, &metric_key).await?,
        json!(label),
        "tenant B reads the product definition, not tenant A's override"
    );
    let path = format!("/v1/metrics/{metric_key}");
    let removed = admin_app(&db, tenant_b)
        .await?
        .oneshot(json_req("DELETE", &path, &json!({}))?)
        .await?;
    assert_eq!(removed.status(), StatusCode::NOT_FOUND, "B DELETE {path}");

    assert_eq!(
        listed_label(&db, tenant_a, &metric_key).await?,
        json!(label),
        "tenant A keeps its override"
    );
    Ok(())
}

fn shared_observation(tenant: Uuid) -> Observation<'static> {
    Observation {
        tenant,
        source_key: "shared",
        measure_key: "events",
        person: super::VISIBLE_PERSON,
        metric_date: "2026-07-05",
        value: 1.0,
    }
}

fn portable_metric(metric_key: &str, source_key: &str, table: &str) -> Value {
    json!({
        "metric_key": metric_key,
        "label": "Tenant A",
        "entity_type": "person",
        "format": "integer",
        "direction": "higher_is_better",
        "computation": "sum",
        "source_key": source_key,
        "observation_sql": format!("SELECT * FROM {table}"),
        "measures": ["events"],
        "dimensions": [],
        "inputs": [{"role": "value", "measure_key": "events"}],
    })
}

async fn exported_keys(app: Router) -> R<Vec<String>> {
    let (status, body) = read(app, "/v1/metrics/export").await?;
    assert_eq!(status, StatusCode::OK, "export answers");
    let metrics = body["metrics"].as_array().cloned().unwrap_or_default();
    Ok(metrics
        .iter()
        .filter_map(|metric| metric["metric_key"].as_str().map(str::to_owned))
        .collect())
}

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn metric_export_and_import_stay_inside_the_callers_tenant() -> R {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let suffix = tenant_a.simple().to_string();
    let table = format!("custom_neighbour_{suffix}");
    let metric_key = format!("custom.n{suffix}");
    let source_key = format!("custom_n{suffix}");
    create_observation_table(
        &ch,
        &table,
        &[shared_observation(tenant_a), shared_observation(tenant_b)],
    )
    .await?;

    let result = async {
        let graph = portable_metric(&metric_key, &source_key, &table);
        let created = admin_app_on(&db, tenant_a, &ch)
            .await?
            .oneshot(json_req("POST", "/v1/metrics", &graph)?)
            .await?;
        assert_eq!(
            created.status(),
            StatusCode::CREATED,
            "seed tenant A's metric"
        );
        let before = serde_json::to_value(fetch_custom_metric(&db, tenant_a, &metric_key).await?)?;

        assert!(
            exported_keys(admin_app_on(&db, tenant_b, &ch).await?)
                .await?
                .is_empty(),
            "tenant B exports none of tenant A's metrics"
        );

        let mut changed = graph.clone();
        changed["label"] = json!("Taken by tenant B");
        let imported = admin_app_on(&db, tenant_b, &ch)
            .await?
            .oneshot(json_req(
                "POST",
                "/v1/metrics/import",
                &json!({ "metrics": [changed] }),
            )?)
            .await?;
        assert_eq!(imported.status(), StatusCode::OK, "tenant B imports");
        let imported = body_json(imported).await?;
        assert_eq!(
            imported,
            json!({ "imported": 1, "skipped": [] }),
            "tenant A's metric with the same keys does not block tenant B"
        );

        assert_eq!(
            serde_json::to_value(fetch_custom_metric(&db, tenant_a, &metric_key).await?)?,
            before,
            "tenant B's import leaves tenant A's metric unchanged"
        );
        assert_eq!(
            exported_keys(admin_app_on(&db, tenant_a, &ch).await?).await?,
            vec![metric_key.clone()],
            "tenant A exports only its own metric"
        );
        R::Ok(())
    }
    .await;

    for tenant in [tenant_a, tenant_b] {
        let _ = crate::domain::metric_crud::delete_custom_metric(&db, tenant, &metric_key).await;
    }
    let _ = ch
        .system_query(&format!("DROP TABLE IF EXISTS {table}"))
        .execute()
        .await;
    result
}

async fn ensure_usage_events(ch: &insight_clickhouse::Client) -> anyhow::Result<()> {
    ch.system_query(USAGE_EVENTS_MIGRATION).execute().await?;
    Ok(())
}

fn page_views(paths: &[&str]) -> Value {
    let records: Vec<Value> = paths
        .iter()
        .map(|path| {
            json!({
                "name": "page_view",
                "context_session_id": "s-shared",
                "context_app_name": "insight-frontend",
                "context_app_version": "0.0.0",
                "data": {"path": path},
            })
        })
        .collect();
    json!({ "meta": {}, "records": records })
}

const USAGE_READS: [&str; 4] = [
    "/v1/usage/summary",
    "/v1/usage/people",
    "/v1/usage/pages",
    "/v1/usage/actions",
];

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn another_tenants_admin_reads_none_of_this_tenants_usage_events() -> R {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };
    ensure_usage_events(&ch).await?;
    create_identity_journal(&ch).await?;
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let path = format!("/neighbour/{}", tenant_a.simple());

    let sent = admin_app_on(&db, tenant_a, &ch)
        .await?
        .oneshot(json_req(
            "POST",
            "/v1/usage/events",
            &page_views(&[&path, &path]),
        )?)
        .await?;
    assert_eq!(
        sent.status(),
        StatusCode::NO_CONTENT,
        "seed tenant A's events"
    );

    let (status, own) = read(admin_app_on(&db, tenant_a, &ch).await?, "/v1/usage/summary").await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        own["totals"]["page_views"], 2,
        "tenant A reads its own events, so the store holds them: {own}"
    );
    let (status, own_pages) =
        read(admin_app_on(&db, tenant_a, &ch).await?, "/v1/usage/pages").await?;
    assert_eq!(status, StatusCode::OK);
    assert!(
        own_pages.to_string().contains(&path),
        "tenant A lists its own page: {own_pages}"
    );

    for uri in USAGE_READS {
        let (status, body) = read(admin_app_on(&db, tenant_b, &ch).await?, uri).await?;
        assert_eq!(status, StatusCode::OK, "tenant B reads {uri}");
        assert!(
            !body.to_string().contains(&path),
            "tenant B's {uri} names none of tenant A's pages: {body}"
        );
        if uri == "/v1/usage/summary" {
            assert_eq!(
                body["totals"],
                json!({"visits": 0, "visitors": 0, "page_views": 0}),
                "tenant B counts none of tenant A's events"
            );
        } else {
            assert_eq!(body["items"], json!([]), "tenant B's {uri} is empty");
        }
    }
    Ok(())
}

struct QuotaUser {
    admin: insight_clickhouse::Client,
    name: String,
}

impl QuotaUser {
    async fn create(
        admin: &insight_clickhouse::Client,
        url: &str,
    ) -> anyhow::Result<(Self, insight_clickhouse::Client)> {
        let name = format!("quota_probe_{}", Uuid::now_v7().simple());
        let password = Uuid::now_v7().simple().to_string();
        let user = Self {
            admin: admin.clone(),
            name,
        };
        for statement in [
            format!(
                "CREATE USER {} IDENTIFIED WITH sha256_password BY '{password}'",
                user.name
            ),
            format!("GRANT SELECT ON product_usage.* TO {}", user.name),
            format!(
                "CREATE QUOTA {0} KEYED BY client_key, user_name \
                 FOR INTERVAL 1 hour MAX queries = {QUOTA_QUERIES} TO {0}",
                user.name
            ),
        ] {
            if let Err(error) = admin.system_query(&statement).execute().await {
                user.drop().await;
                return Err(error.into());
            }
        }
        let client = insight_clickhouse::Client::new(
            insight_clickhouse::Config::new(url, "default").with_auth(user.name.clone(), password),
        );
        Ok((user, client))
    }

    async fn drop(self) {
        for statement in [
            format!("DROP QUOTA IF EXISTS {}", self.name),
            format!("DROP USER IF EXISTS {}", self.name),
        ] {
            let _ = self.admin.system_query(&statement).execute().await;
        }
    }
}

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn a_tenant_that_spends_its_clickhouse_quota_does_not_refuse_another_tenant() -> R {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(admin) = client_or_skip() else {
        return Ok(());
    };
    ensure_usage_events(&admin).await?;
    let url = std::env::var(URL_VAR)?;
    let (user, ch) = QuotaUser::create(&admin, &url).await?;
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());

    // SAFETY: a failed assert must not skip the drop, or the probe user stays on the server.
    let result = AssertUnwindSafe(async {
        let mut spent = false;
        for _ in 0..=QUOTA_QUERIES {
            let (status, _) =
                read(admin_app_on(&db, tenant_a, &ch).await?, "/v1/usage/summary").await?;
            if status == StatusCode::TOO_MANY_REQUESTS {
                spent = true;
                break;
            }
            assert_eq!(status, StatusCode::OK, "tenant A reads inside its quota");
        }
        assert!(
            spent,
            "tenant A spends its quota of {QUOTA_QUERIES} queries"
        );

        let (status, _) =
            read(admin_app_on(&db, tenant_b, &ch).await?, "/v1/usage/summary").await?;
        assert_eq!(
            status,
            StatusCode::OK,
            "tenant A's spent quota does not refuse tenant B"
        );
        let (status, _) =
            read(admin_app_on(&db, tenant_a, &ch).await?, "/v1/usage/summary").await?;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "tenant B's read does not refill tenant A's quota"
        );
        R::Ok(())
    })
    .catch_unwind()
    .await;

    user.drop().await;
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}
