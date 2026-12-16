use uuid::Uuid;

use super::tests::{IdRow, OTHER_TENANT, R, TENANT, ctx, live_client, run};
use crate::{Client, Config, Error, QuotaExceeded, test_support};

#[tokio::test]
async fn a_tenant_query_counts_against_its_tenant_and_binds_no_filter() -> R {
    let capture = test_support::Capture::start().await?;
    let client = Client::new(Config::new(capture.url(), "insight"));

    client
        .tenant_query(TENANT, "SELECT id FROM gold.a WHERE insight_tenant_id = ?")?
        .bind(TENANT)
        .fetch_all::<IdRow>()
        .await?;
    client
        .tenant_query(
            OTHER_TENANT,
            "SELECT id FROM gold.a WHERE insight_tenant_id = ?",
        )?
        .bind(OTHER_TENANT)
        .fetch_all::<IdRow>()
        .await?;

    let received = capture.received();
    let [own, other] = received.as_slice() else {
        panic!("two requests are sent: {received:?}");
    };
    assert_eq!(own.pair("quota_key"), Some(TENANT.to_string().as_str()));
    assert_eq!(
        other.pair("quota_key"),
        Some(OTHER_TENANT.to_string().as_str())
    );
    assert_eq!(own.pair("additional_table_filters"), None);
    assert_eq!(
        own.pair("max_execution_time"),
        Some("30"),
        "keeps the bounds"
    );
    Ok(())
}

#[tokio::test]
async fn an_unfiltered_read_spends_its_tenant_s_bucket_and_binds_no_filter() -> R {
    let capture = test_support::Capture::start().await?;
    let client = Client::new(Config::new(capture.url(), "insight"));

    for tenant in [TENANT, OTHER_TENANT] {
        client
            .scoped(&ctx(tenant)?)?
            .unfiltered("SELECT id FROM ledger.ticks")
            .fetch_all::<IdRow>()
            .await?;
    }

    let received = capture.received();
    let [own, other] = received.as_slice() else {
        panic!("two requests are sent: {received:?}");
    };
    assert_eq!(own.pair("quota_key"), Some(TENANT.to_string().as_str()));
    assert_eq!(
        other.pair("quota_key"),
        Some(OTHER_TENANT.to_string().as_str())
    );
    assert_eq!(own.pair("additional_table_filters"), None);
    Ok(())
}

#[tokio::test]
async fn a_refusal_of_the_server_reads_as_a_spent_quota() -> R {
    let capture = test_support::Capture::refusing(
        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        "Code: 201. DB::Exception: Quota for user `u` for 60s has been exceeded",
    )
    .await?;
    let client = Client::new(Config::new(capture.url(), "insight"));

    let refused = client
        .tenant_query(TENANT, "SELECT id FROM gold.a")?
        .fetch_all::<IdRow>()
        .await;

    let error = refused.err().ok_or("the read should fail")?;
    assert_eq!(
        QuotaExceeded::from_error(&error).map(|q| q.retry_after().as_secs()),
        Some(60),
        "{error}"
    );
    Ok(())
}

#[test]
fn a_tenant_query_for_the_nil_tenant_is_refused() {
    let client = Client::new(Config::new("http://ch:8123", "insight"));

    let refused = client.tenant_query(Uuid::nil(), "SELECT 1");

    assert!(matches!(refused, Err(Error::InvalidQuery(_))));
}

const QUERIES_PER_INTERVAL: u32 = 2;

/// One quota keyed by tenant: a tenant that spends its bucket is refused with
/// 201, and the other tenant's reads on the same service user still run.
#[tokio::test]
async fn a_spent_tenant_bucket_refuses_that_tenant_only() -> R {
    let Some(admin) = live_client() else {
        return Ok(());
    };
    let suffix = Uuid::new_v4().simple().to_string();
    let table = format!("default.quota_facts_{suffix}");
    let user = format!("quota_user_{suffix}");
    let quota = format!("quota_tenant_{suffix}");
    let password = format!("Quota-{suffix}");

    run(
        &admin,
        &format!(
            "CREATE TABLE {table} (insight_tenant_id UUID, id UInt64) \
             ENGINE = MergeTree ORDER BY (insight_tenant_id, id)"
        ),
    )
    .await?;
    run(
        &admin,
        &format!("INSERT INTO {table} VALUES ('{TENANT}', 1), ('{OTHER_TENANT}', 2)"),
    )
    .await?;
    run(
        &admin,
        &format!("CREATE USER {user} IDENTIFIED BY '{password}'"),
    )
    .await?;
    run(&admin, &format!("GRANT SELECT ON {table} TO {user}")).await?;
    run(
        &admin,
        &format!(
            "CREATE QUOTA {quota} KEYED BY client_key, user_name \
             FOR INTERVAL 1 hour MAX queries = {QUERIES_PER_INTERVAL} TO {user}"
        ),
    )
    .await?;

    let service = Client::new(
        Config::new(admin.config().url.clone(), "default").with_auth(user.clone(), password),
    );
    let outcome = spend_and_compare(&service, &table).await;

    run(&admin, &format!("DROP QUOTA IF EXISTS {quota}")).await?;
    run(&admin, &format!("DROP USER IF EXISTS {user}")).await?;
    run(&admin, &format!("DROP TABLE IF EXISTS {table}")).await?;
    outcome
}

async fn spend_and_compare(service: &Client, table: &str) -> R {
    let sql = format!("SELECT id FROM {table}");
    let by_filter = format!("SELECT id FROM {table} WHERE insight_tenant_id = ?");

    for _ in 0..QUERIES_PER_INTERVAL {
        let rows: Vec<IdRow> = service
            .scoped(&ctx(TENANT)?)?
            .query(&sql)?
            .fetch_all()
            .await?;
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [1]);
    }

    let scoped = service
        .scoped(&ctx(TENANT)?)?
        .query(&sql)?
        .fetch_all::<IdRow>()
        .await;
    let unscoped = service
        .tenant_query(TENANT, &by_filter)?
        .bind(TENANT)
        .fetch_all::<IdRow>()
        .await;
    for refused in [scoped, unscoped] {
        let Err(error) = refused else {
            return Err("a read past the bucket should be refused".into());
        };
        let quota = QuotaExceeded::from_error(&error)
            .ok_or_else(|| format!("should read as a spent quota: {error}"))?;
        assert_eq!(quota.retry_after().as_secs(), 3600, "{error}");
    }

    let other: Vec<IdRow> = service
        .scoped(&ctx(OTHER_TENANT)?)?
        .query(&sql)?
        .fetch_all()
        .await?;
    let other_by_filter: Vec<IdRow> = service
        .tenant_query(OTHER_TENANT, &by_filter)?
        .bind(OTHER_TENANT)
        .fetch_all()
        .await?;
    assert_eq!(other.iter().map(|r| r.id).collect::<Vec<_>>(), [2]);
    assert_eq!(
        other_by_filter.iter().map(|r| r.id).collect::<Vec<_>>(),
        [2]
    );
    Ok(())
}
