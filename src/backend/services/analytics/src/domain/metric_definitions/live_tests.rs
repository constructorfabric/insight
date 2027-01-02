use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, Statement, Value};
use uuid::Uuid;

use crate::domain::metric_definitions::error_code::SchemaStatus;
use crate::domain::metric_definitions::listing::list_definition_views;
use crate::domain::metric_definitions::repository::{
    OldestObservation, load_definitions_with_ids, update_definition_status, update_evidence_status,
    update_source_status,
};
use crate::domain::metric_definitions::test_fixture::DrilldownFixture;
use crate::domain::metric_definitions::validator::MetricDefinitionValidator;
use crate::domain::metric_drilldown::load_capabilities;

const ENV_VAR: &str = "INTEGRATION_TESTS_MARIADB_URL";

async fn connect_or_skip() -> Option<DatabaseConnection> {
    let Ok(url) = std::env::var(ENV_VAR) else {
        eprintln!("skipping: {ENV_VAR} not set");
        return None;
    };
    let mut opts = ConnectOptions::new(url);
    opts.max_connections(2).sqlx_logging(false);
    match Database::connect(opts).await {
        Ok(db) => Some(db),
        Err(e) => {
            eprintln!("skipping: cannot connect to {ENV_VAR}: {e}");
            None
        }
    }
}

async fn a_product_metric_key(db: &DatabaseConnection) -> Result<String, sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT metric_key FROM metric_definitions \
             WHERE insight_tenant_id IS NULL AND entity_type = 'person' \
             ORDER BY metric_key LIMIT 1",
        ))
        .await?
        .ok_or_else(|| sea_orm::DbErr::Custom("no seeded product definitions".to_owned()))?;
    row.try_get("", "metric_key")
}

async fn insert_definition(
    db: &DatabaseConnection,
    tenant: Uuid,
    metric_key: &str,
    label: &str,
) -> Result<Uuid, sea_orm::DbErr> {
    let id = Uuid::now_v7();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO metric_definitions \
            (id, insight_tenant_id, metric_key, label, format, direction, entity_type, computation_type, origin) \
         VALUES (?, ?, ?, ?, 'integer', 'higher_is_better', 'person', 'sum', 'custom')",
        [
            Value::Bytes(Some(id.as_bytes().to_vec())),
            Value::Bytes(Some(tenant.as_bytes().to_vec())),
            Value::from(metric_key),
            Value::from(label),
        ],
    ))
    .await?;
    Ok(id)
}

async fn stored_last_observed(
    db: &DatabaseConnection,
    id: Uuid,
) -> Result<Option<chrono::NaiveDate>, sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT last_observed_date FROM metric_definitions WHERE id = ?",
            [Value::Bytes(Some(id.as_bytes().to_vec()))],
        ))
        .await?
        .ok_or_else(|| sea_orm::DbErr::Custom("definition disappeared".to_owned()))?;
    row.try_get("", "last_observed_date")
}

async fn stored_first_observed(
    db: &DatabaseConnection,
    id: Uuid,
) -> Result<Option<chrono::NaiveDate>, sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT first_observed_date FROM metric_definitions WHERE id = ?",
            [Value::Bytes(Some(id.as_bytes().to_vec()))],
        ))
        .await?
        .ok_or_else(|| sea_orm::DbErr::Custom("definition disappeared".to_owned()))?;
    row.try_get("", "first_observed_date")
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn listing_serves_the_built_in_row_and_ignores_a_tenant_row() -> anyhow::Result<()> {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let tenant = Uuid::now_v7();
    let metric_key = a_product_metric_key(&db).await?;
    let label = format!("tenant-row-{}", Uuid::now_v7().simple());
    insert_definition(&db, tenant, &metric_key, &label).await?;

    let response = list_definition_views(&db, false).await?;

    let keys = response
        .metrics
        .iter()
        .map(|m| m.metric_key.clone())
        .collect::<Vec<_>>();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted, "listing must be sorted by metric_key");
    assert_eq!(
        keys.iter().filter(|k| **k == metric_key).count(),
        1,
        "a tenant row adds no second entry for the key"
    );
    let row = response
        .metrics
        .iter()
        .find(|m| m.metric_key == metric_key)
        .ok_or_else(|| anyhow::anyhow!("built-in key present"))?;
    assert_ne!(row.label, label, "the built-in row wins over a tenant row");
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn update_definition_status_advances_but_never_regresses_freshness() -> anyhow::Result<()> {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let tenant = Uuid::now_v7();
    let id = insert_definition(&db, tenant, "git.commits", "freshness-probe").await?;

    let newer = "2026-07-20".parse::<chrono::NaiveDate>()?;
    let older = "2026-01-01".parse::<chrono::NaiveDate>()?;
    let newest = "2026-07-31".parse::<chrono::NaiveDate>()?;

    let seen = OldestObservation::At(older);

    update_definition_status(&db, id, SchemaStatus::Ok, None, seen, Some(newer)).await?;
    assert_eq!(stored_last_observed(&db, id).await?, Some(newer));

    update_definition_status(&db, id, SchemaStatus::Ok, None, seen, Some(older)).await?;
    assert_eq!(stored_last_observed(&db, id).await?, Some(newer));

    update_definition_status(
        &db,
        id,
        SchemaStatus::Ok,
        None,
        OldestObservation::Absent,
        None,
    )
    .await?;
    assert_eq!(stored_last_observed(&db, id).await?, Some(newer));

    update_definition_status(&db, id, SchemaStatus::Ok, None, seen, Some(newest)).await?;
    assert_eq!(stored_last_observed(&db, id).await?, Some(newest));
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn update_definition_status_tracks_the_oldest_date_still_held() -> anyhow::Result<()> {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let tenant = Uuid::now_v7();
    let id = insert_definition(&db, tenant, "git.commits", "collection-start-probe").await?;

    let start = "2026-01-01".parse::<chrono::NaiveDate>()?;
    let later_start = "2026-03-01".parse::<chrono::NaiveDate>()?;
    let last = "2026-07-31".parse::<chrono::NaiveDate>()?;

    update_definition_status(
        &db,
        id,
        SchemaStatus::Ok,
        None,
        OldestObservation::At(start),
        Some(last),
    )
    .await?;
    assert_eq!(stored_first_observed(&db, id).await?, Some(start));

    update_definition_status(
        &db,
        id,
        SchemaStatus::Ok,
        None,
        OldestObservation::At(later_start),
        Some(last),
    )
    .await?;
    assert_eq!(stored_first_observed(&db, id).await?, Some(later_start));

    update_definition_status(
        &db,
        id,
        SchemaStatus::Ok,
        None,
        OldestObservation::Absent,
        None,
    )
    .await?;
    assert_eq!(stored_first_observed(&db, id).await?, None);

    update_definition_status(
        &db,
        id,
        SchemaStatus::Ok,
        None,
        OldestObservation::At(start),
        Some(last),
    )
    .await?;
    update_definition_status(
        &db,
        id,
        SchemaStatus::Ok,
        None,
        OldestObservation::Unknown,
        None,
    )
    .await?;
    assert_eq!(stored_first_observed(&db, id).await?, Some(start));
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn drilldown_capabilities_follow_healthy_evidence_metadata() -> anyhow::Result<()> {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits", "tasks.closed"], &[]).await?;
    let commits = fixture.key("git.commits");
    let closed = fixture.key("tasks.closed");
    let keys = vec![commits.clone(), closed.clone(), "missing.metric".to_owned()];
    let result = async {
        let capabilities = load_capabilities(&db, &keys).await?;
        anyhow::ensure!(capabilities.contains_key(&commits));
        anyhow::ensure!(capabilities.contains_key(&closed));
        anyhow::ensure!(!capabilities.contains_key("missing.metric"));
        anyhow::ensure!(load_capabilities(&db, &[]).await?.is_empty());
        Ok(())
    }
    .await;
    fixture.delete(&db).await?;
    result
}

async fn bind_to_source(
    db: &DatabaseConnection,
    definition_id: Uuid,
    source_id: Uuid,
) -> Result<(), sea_orm::DbErr> {
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE metric_definitions SET schema_status = 'ok' WHERE id = ?",
        [Value::Bytes(Some(definition_id.as_bytes().to_vec()))],
    ))
    .await?;
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO metric_definition_inputs \
            (id, metric_definition_id, input_role, source_measure_id) \
         SELECT ?, ?, 'value', id FROM metric_source_measures WHERE source_id = ?",
        [
            Value::Bytes(Some(Uuid::now_v7().as_bytes().to_vec())),
            Value::Bytes(Some(definition_id.as_bytes().to_vec())),
            Value::Bytes(Some(source_id.as_bytes().to_vec())),
        ],
    ))
    .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn a_tenant_row_does_not_change_the_definition_or_drilldown_of_a_built_in_key()
-> anyhow::Result<()> {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let other_source = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let commits = fixture.key("git.commits");
    let tenant_row = insert_definition(&db, Uuid::now_v7(), &commits, "tenant row").await?;
    let result = async {
        bind_to_source(&db, tenant_row, other_source.source_id).await?;
        let keys = vec![commits.clone()];

        let definitions = load_definitions_with_ids(&db, &keys)
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        let (definition_id, _) = definitions
            .get(&commits)
            .ok_or_else(|| anyhow::anyhow!("the built-in definition loads"))?;
        anyhow::ensure!(*definition_id != tenant_row, "the tenant row is not loaded");

        let capabilities = load_capabilities(&db, &keys).await?;
        anyhow::ensure!(
            capabilities.contains_key(&commits),
            "the tenant row on another source does not break the drilldown"
        );
        Ok(())
    }
    .await;
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "DELETE FROM metric_definitions WHERE id = ?",
        [Value::Bytes(Some(tenant_row.as_bytes().to_vec()))],
    ))
    .await?;
    fixture.delete(&db).await?;
    other_source.delete(&db).await?;
    result
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn evidence_status_writer_is_revision_conditional() -> anyhow::Result<()> {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let result = async {
        let revision = fixture.config_revision(&db).await?;
        update_evidence_status(
            &db,
            fixture.source_id,
            &revision,
            SchemaStatus::Error,
            Some(crate::domain::metric_definitions::error_code::MetricSchemaErrorCode::Unknown),
        )
        .await?;
        let current = fixture.statuses(&db).await?;
        anyhow::ensure!(
            current
                == (
                    "ok".to_owned(),
                    "error".to_owned(),
                    Some("unknown".to_owned())
                )
        );
        update_evidence_status(
            &db,
            fixture.source_id,
            "1970-01-01 00:00:00.000000",
            SchemaStatus::Ok,
            None,
        )
        .await?;
        let stale = fixture.statuses(&db).await?;
        anyhow::ensure!(
            stale == current,
            "stale evidence status write changed {current:?} to {stale:?}"
        );
        Ok(())
    }
    .await;
    fixture.delete(&db).await?;
    result
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn source_status_writer_is_revision_conditional() -> anyhow::Result<()> {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &["repository"]).await?;
    let result = async {
        let revision = fixture.config_revision(&db).await?;
        update_source_status(
            &db,
            fixture.source_id,
            &revision,
            SchemaStatus::Error,
            Some(
                crate::domain::metric_definitions::error_code::MetricSchemaErrorCode::TableNotFound,
            ),
        )
        .await?;
        let current = fixture.statuses(&db).await?;
        anyhow::ensure!(
            current.0 == "error",
            "revision-matched write did not land: {current:?}"
        );

        update_source_status(
            &db,
            fixture.source_id,
            "1970-01-01 00:00:00.000000",
            SchemaStatus::Ok,
            None,
        )
        .await?;
        let stale = fixture.statuses(&db).await?;
        anyhow::ensure!(
            stale == current,
            "stale source status write changed {current:?} to {stale:?}"
        );
        Ok(())
    }
    .await;
    fixture.delete(&db).await?;
    result
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn invalid_evidence_reference_is_an_error_not_unchecked() -> anyhow::Result<()> {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let result = async {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE metric_sources SET evidence_ref = ? WHERE id = ?",
            [
                Value::from("Not A Relation"),
                Value::Bytes(Some(fixture.source_id.as_bytes().to_vec())),
            ],
        ))
        .await?;
        let invalidated = fixture.statuses(&db).await?;
        anyhow::ensure!(
            invalidated.1 == "unchecked",
            "changing evidence_ref must invalidate the probe: {invalidated:?}"
        );

        let ch = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            "http://127.0.0.1:1",
            "analytics",
        ));
        MetricDefinitionValidator::new(db.clone(), ch)
            .validate_all()
            .await;

        let after = fixture.statuses(&db).await?;
        anyhow::ensure!(
            after.1 == "error" && after.2.as_deref() == Some("unknown"),
            "an unparseable evidence_ref must fail closed as an error: {after:?}"
        );
        Ok(())
    }
    .await;
    fixture.delete(&db).await?;
    result
}

#[tokio::test]
#[ignore = "requires live MariaDB 11+; set INTEGRATION_TESTS_MARIADB_URL to enable"]
async fn metric_definition_validator_handles_unavailable_clickhouse() -> anyhow::Result<()> {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let result = async {
        let before = fixture.statuses(&db).await?;
        let ch = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            "http://127.0.0.1:1",
            "analytics",
        ));
        MetricDefinitionValidator::new(db.clone(), ch)
            .validate_all()
            .await;
        let after = fixture.statuses(&db).await?;
        anyhow::ensure!(
            after == before,
            "unavailable ClickHouse changed source status from {before:?} to {after:?}"
        );
        Ok(())
    }
    .await;
    fixture.delete(&db).await?;
    result
}
