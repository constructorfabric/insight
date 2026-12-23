use std::sync::Arc;

use insight_v3_core::host::MetricResults as _;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    ObservedAccount, TestResult, VISIBLE_PERSON, bind_account, build_state_with_ch,
    connect_or_skip, create_identity_relations, create_observation_relation, entity_field,
    map_email,
};
use crate::api::v3_host::V3MetricResults;
use crate::domain::metric_definitions::test_fixture::DrilldownFixture;
use crate::live_clickhouse::client_or_skip;

fn commits_of(metric_key: &str, person: Uuid) -> Value {
    json!({
        "entity": { "type": "person", "ids": [person.to_string()] },
        "period": { "from": "2026-07-01", "to": "2026-07-28" },
        "metrics": [{ "metric_key": metric_key, "views": [{ "view": "period" }] }]
    })
}

fn period_value(answer: &Value, person: Uuid) -> Value {
    entity_field(&answer["metrics"][0]["views"][0]["values"], person, "value")
}

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn the_v3_gear_reads_the_built_in_values_of_its_own_tenant_only() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let metric_key = fixture.key("git.commits");
    let suffix = fixture.tenant_id.simple().to_string();
    let relation = format!("insight.test_{suffix}_metric_observations");
    create_observation_relation(&ch, &relation).await?;

    let email = format!("person-{suffix}@example.test");
    let source_id = format!("source-{suffix}");
    let account_id = format!("account-{suffix}");
    let account = ObservedAccount {
        source_type: "github",
        source_id: &source_id,
        account_id: &account_id,
    };
    let other_tenant = Uuid::now_v7();
    ch.system_query(&format!(
        "INSERT INTO {relation} VALUES \
         ('{tenant}', 'test_{suffix}', 'person', '{email}', '', '', '', \
          toDate('2026-07-05'), 'value_count', now64(3), 3, NULL, []), \
         ('{other_tenant}', 'test_{suffix}', 'person', '{email}', '', '', '', \
          toDate('2026-07-05'), 'value_count', now64(3), 300, NULL, [])",
        tenant = fixture.tenant_id,
    ))
    .execute()
    .await?;
    create_identity_relations(&ch).await?;
    for tenant in [fixture.tenant_id, other_tenant] {
        map_email(&ch, tenant, &email, VISIBLE_PERSON).await?;
        bind_account(&ch, tenant, &account, VISIBLE_PERSON).await?;
    }

    let result: anyhow::Result<()> = async {
        let dead_identity = insight_identity::IdentityClient::new("http://127.0.0.1:1")?;
        let state = Arc::new(build_state_with_ch(db.clone(), dead_identity, ch.clone()));
        let analytics = V3MetricResults::new(state);

        let own = analytics
            .metric_results(fixture.tenant_id, commits_of(&metric_key, VISIBLE_PERSON))
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        anyhow::ensure!(
            period_value(&own, VISIBLE_PERSON) == json!(3.0),
            "the gear reads the rows of its tenant, got {own}"
        );

        let other = analytics
            .metric_results(other_tenant, commits_of(&metric_key, VISIBLE_PERSON))
            .await;
        let other_value = other
            .as_ref()
            .map(|answer| period_value(answer, VISIBLE_PERSON));
        anyhow::ensure!(
            !matches!(other_value, Ok(ref value) if *value == json!(3.0)),
            "the other tenant must not read the first tenant's rows, got {other:?}"
        );
        Ok(())
    }
    .await;
    let _ = ch
        .system_query(&format!("DROP TABLE IF EXISTS {relation}"))
        .execute()
        .await;
    fixture.delete(&db).await?;
    result.map_err(Into::into)
}

fn offline_analytics() -> anyhow::Result<V3MetricResults> {
    let identity = insight_identity::IdentityClient::new("http://127.0.0.1:1")?;
    let state = build_state_with_ch(
        sea_orm::DatabaseConnection::default(),
        identity,
        super::dead_ch(),
    );
    Ok(V3MetricResults::new(Arc::new(state)))
}

#[tokio::test]
async fn the_v3_gear_gets_a_bad_request_for_a_body_analytics_cannot_read() -> TestResult {
    let analytics = offline_analytics()?;

    let Err(error) = analytics
        .metric_results(Uuid::now_v7(), json!({ "metrics": "not a list" }))
        .await
    else {
        panic!("a body analytics cannot read is refused");
    };

    assert_eq!(error.status_code(), 400, "{error:?}");
    Ok(())
}

#[tokio::test]
async fn the_v3_gear_cannot_read_without_a_tenant() -> TestResult {
    let analytics = offline_analytics()?;

    let Err(error) = analytics
        .metric_results(Uuid::nil(), commits_of("git.commits", VISIBLE_PERSON))
        .await
    else {
        panic!("a read with the nil tenant is refused");
    };

    assert_eq!(error.status_code(), 500, "{error:?}");
    Ok(())
}
