use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

use super::*;
use crate::infra::cluster_stub::{Scenario, Stub};

const INSTALL: Uuid = Uuid::from_u128(0xa000_0000_0000_4000_8000_0000_0000_0001);
const NEIGHBOUR: Uuid = Uuid::from_u128(0xb000_0000_0000_4000_8000_0000_0000_0002);

async fn admin_of(
    db: &DatabaseConnection,
    history: &Mock,
    tenant: Uuid,
    connector: &str,
) -> Result<Harness, Box<dyn std::error::Error>> {
    let workflow = Stub::start_in(
        crate::domain::connector_schedules::Tenant::parse(tenant).ok_or("nil tenant")?,
        Scenario::Accept,
        connector,
        "main",
    )
    .await?;
    let cluster = workflow.cluster.clone();
    harness_with_client(
        db.clone(),
        history.url(),
        context_in("user", &[], tenant)?,
        true,
        workflow,
        cluster,
    )
    .await
}

async fn pause(
    h: &Harness,
    history: &Mock,
    uri: &str,
    etag: &str,
    suspended: bool,
) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
    history.add(handlers::provide([configured_instance_record()]));
    let response = h
        .app
        .clone()
        .oneshot(request(
            "PUT",
            uri,
            Some(etag),
            &json!({"suspended": suspended}),
        )?)
        .await?;
    Ok((response.status(), body(response).await?))
}

async fn rows(
    db: &DatabaseConnection,
    table: &str,
    connector: &str,
) -> Result<i64, sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::MySql,
            format!("SELECT COUNT(*) AS n FROM {table} WHERE connector = ?"),
            [connector.into()],
        ))
        .await?
        .ok_or_else(|| sea_orm::DbErr::RecordNotFound(table.to_owned()))?;
    row.try_get("", "n")
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn two_tenants_keep_separate_schedules_and_suspensions_for_one_instance_name() -> R {
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let (connector, uri) = identity();
    let pause_uri = format!("{uri}/suspension");
    let history = Mock::new();
    let install = admin_of(&db, &history, INSTALL, &connector).await?;
    let neighbour = admin_of(&db, &history, NEIGHBOUR, &connector).await?;

    let (status, saved) = send(
        (&install, &history),
        "PUT",
        &uri,
        Some("\"0\""),
        &["0 3 * * *"],
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["revision"], 1);
    let (status, saved) = send(
        (&neighbour, &history),
        "PUT",
        &uri,
        Some("\"0\""),
        &["0 5 * * *"],
    )
    .await?;
    assert_eq!(
        status,
        StatusCode::OK,
        "the neighbour's first save: {saved}"
    );
    assert_eq!(saved["revision"], 1);

    let (_, read) = send((&install, &history), "GET", &uri, None, &[]).await?;
    assert_eq!(read["requested"]["crons"], json!(["0 3 * * *"]));
    let (_, read) = send((&neighbour, &history), "GET", &uri, None, &[]).await?;
    assert_eq!(read["requested"]["crons"], json!(["0 5 * * *"]));

    let (status, paused) = pause(&install, &history, &pause_uri, "\"suspend-0\"", true).await?;
    assert_eq!(status, StatusCode::OK, "{paused}");
    assert_eq!(paused["suspension"]["manual"], true);
    let (_, read) = send((&neighbour, &history), "GET", &uri, None, &[]).await?;
    assert_eq!(read["suspension"]["manual"], false, "{read}");
    let (status, paused) = pause(&neighbour, &history, &pause_uri, "\"suspend-0\"", true).await?;
    assert_eq!(status, StatusCode::OK, "{paused}");
    let etag = paused["suspension"]["etag"].as_str().ok_or("etag")?;
    let (status, resumed) = pause(&neighbour, &history, &pause_uri, etag, false).await?;
    assert_eq!(status, StatusCode::OK, "{resumed}");
    let (_, read) = send((&install, &history), "GET", &uri, None, &[]).await?;
    assert_eq!(read["suspension"]["manual"], true, "{read}");

    let (status, _) = send((&neighbour, &history), "DELETE", &uri, Some("\"1\""), &[]).await?;
    assert_eq!(status, StatusCode::OK);
    let (_, read) = send((&install, &history), "GET", &uri, None, &[]).await?;
    assert_eq!(read["requested"]["crons"], json!(["0 3 * * *"]));
    assert_eq!(rows(&db, "connector_schedules", &connector).await?, 2);
    assert_eq!(rows(&db, "connector_suspensions", &connector).await?, 2);

    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "DELETE FROM connector_suspensions WHERE connector = ?",
        [connector.clone().into()],
    ))
    .await?;
    clear(&db, &connector).await
}
