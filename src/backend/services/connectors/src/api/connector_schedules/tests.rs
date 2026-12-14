use axum::http::StatusCode;
use clickhouse::test::{Mock, handlers};
use sea_orm::{DbBackend, MockDatabase};
use serde_json::json;
use tower::ServiceExt;

use super::support::{
    ConfiguredInstanceRecord, R, body, context, context_in, harness, harness_for_cluster, request,
};
use crate::infra::cluster_stub::Scenario;

#[tokio::test]
async fn suspension_requires_admin_a_boolean_and_a_suspension_etag() -> R {
    for (admin, suspended, etag, expected) in [
        (false, json!(true), None, StatusCode::FORBIDDEN),
        (true, json!("true"), None, StatusCode::BAD_REQUEST),
        (true, json!(true), None, StatusCode::PRECONDITION_REQUIRED),
        (true, json!(true), Some("\"0\""), StatusCode::BAD_REQUEST),
        (true, json!(true), Some("*"), StatusCode::BAD_REQUEST),
    ] {
        let fixture = harness(
            MockDatabase::new(DbBackend::MySql).into_connection(),
            "http://127.0.0.1:1",
            context("user", &[])?,
            admin,
        )
        .await?;
        let response = fixture
            .app
            .clone()
            .oneshot(request(
                "PUT",
                "/v1/connectors/example-tracker/main/schedule/suspension",
                etag,
                &json!({"suspended": suspended}),
            )?)
            .await?;
        assert_eq!(response.status(), expected);
        assert!(fixture.workflow.patches().await.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn suspension_checks_membership_even_when_all_write_slots_are_busy() -> R {
    let clickhouse = Mock::new();
    clickhouse.add(handlers::provide(Vec::<ConfiguredInstanceRecord>::new()));
    let fixture = harness(
        MockDatabase::new(DbBackend::MySql).into_connection(),
        clickhouse.url(),
        context("user", &[])?,
        true,
    )
    .await?;
    let _slots = fixture.state.schedule_slots.acquire_many(4).await?;
    let response = fixture
        .app
        .clone()
        .oneshot(request(
            "PUT",
            "/v1/connectors/example-tracker/main/schedule/suspension",
            Some("\"suspend-current\""),
            &json!({"suspended": true}),
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(fixture.workflow.patches().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn resource_patch_rejects_out_of_range_values_and_unknown_fields() -> R {
    let fixture = harness(
        MockDatabase::new(DbBackend::MySql).into_connection(),
        "http://127.0.0.1:1",
        context("user", &[])?,
        true,
    )
    .await?;
    for (patch, field) in [
        (json!({"dbt_cpu_millis": 0}), "dbt_cpu_millis"),
        (
            json!({"dbt_query_memory_bytes": 1}),
            "dbt_query_memory_bytes",
        ),
        (json!({"dbt_memory_bytes": 1u64 << 53}), "dbt_memory_bytes"),
        (json!({"dbt_cpu": 1}), "body"),
    ] {
        let response = fixture
            .app
            .clone()
            .oneshot(request(
                "PATCH",
                "/v1/connectors/example-tracker/main/schedule",
                Some("\"0\""),
                &patch,
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{patch}");
        let violation = body(response).await?;
        assert_eq!(
            violation["context"]["field_violations"][0]["field"], field,
            "{patch}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_caller_without_a_tenant_is_refused_by_every_schedule_and_sync_operation() -> R {
    let schedule = "/v1/connectors/example-tracker/main/schedule";
    let syncs = "/v1/connectors/example-tracker/main/syncs";
    let cancel = format!("{syncs}/{}/cancel", uuid::Uuid::from_u128(7));
    let operations = [
        ("GET", schedule.to_owned(), json!(null)),
        ("PUT", schedule.to_owned(), json!({"crons": ["0 6 * * *"]})),
        (
            "PATCH",
            schedule.to_owned(),
            json!({"cpu_millicores": null}),
        ),
        ("DELETE", schedule.to_owned(), json!(null)),
        (
            "PUT",
            format!("{schedule}/suspension"),
            json!({"suspended": true}),
        ),
        ("POST", syncs.to_owned(), json!(null)),
        (
            "POST",
            cancel,
            json!({"execution_started_at": "2026-01-15T12:00:00Z"}),
        ),
    ];
    for (method, uri, payload) in operations {
        let fixture = harness_for_cluster(
            MockDatabase::new(DbBackend::MySql).into_connection(),
            "http://127.0.0.1:1",
            context_in("user", &[], uuid::Uuid::nil())?,
            true,
            Scenario::Accept,
            "example-tracker",
        )
        .await?;
        let mut call = request(method, &uri, Some("\"0\""), &payload)?;
        call.headers_mut().insert(
            "Idempotency-Key",
            uuid::Uuid::from_u128(8).to_string().parse()?,
        );

        let response = fixture.app.clone().oneshot(call).await?;

        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "{method} {uri} must refuse a caller without a tenant"
        );
        assert!(
            fixture.workflow.patches().await.is_empty(),
            "{method} {uri}"
        );
    }
    Ok(())
}
