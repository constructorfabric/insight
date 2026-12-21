use chrono::Utc;

use super::super::model::{RunOutcome, RunResult};
use super::super::read::read_results;
use super::{MIGRATION, TABLE, TENANT, ago, apply_migration, caller, client_or_skip, truncate};

const OTHER_TENANT: &str = "00000000-0000-0000-0000-00000004438e";

async fn insert_results(ch: &insight_clickhouse::Client, rows: &[(&str, &str, &str, &str, &str)]) {
    let values: Vec<String> = rows
        .iter()
        .map(|(ts, tenant, event, revision, reason)| {
            format!(
                "(toDateTime64('{ts}', 3, 'UTC'), '', 'github', '{tenant}', 'main', \
                 '{event}', '{revision}', '{reason}')"
            )
        })
        .collect();
    let sql = format!(
        "INSERT INTO {TABLE} (ts, tick_id, connector, insight_tenant_id, source_id, event, \
         secret_revision, reason) VALUES {}",
        values.join(", ")
    );
    ch.system_query(&sql)
        .execute()
        .await
        .expect("insert results");
}

async fn results(ch: &insight_clickhouse::Client, revisions: &[&str]) -> Vec<RunResult> {
    let mut results = read_results(ch.scoped(&caller()).expect("scope"), revisions)
        .await
        .expect("read results");
    results.sort_by(|left, right| left.revision.cmp(&right.revision));
    results
}

#[tokio::test]
#[ignore = "needs a live ClickHouse"]
async fn each_revision_answers_with_its_own_latest_result_for_the_caller_s_tenant_only() {
    let Some(ch) = client_or_skip() else { return };
    let _guard = crate::test_support::SYNC_EVENTS_LOCK.lock().await;
    ch.system_query("CREATE DATABASE IF NOT EXISTS ingestion_history")
        .execute()
        .await
        .expect("create sync history database");
    apply_migration(&ch, MIGRATION).await;
    truncate(&ch).await;

    let now = Utc::now();
    let (older, newer) = (ago(now, 30), ago(now, 15));
    insert_results(
        &ch,
        &[
            (
                &older,
                TENANT,
                "connector.check_failed",
                "10",
                "The token expired.",
            ),
            (
                &older,
                TENANT,
                "connector.check_failed",
                "11",
                "The check did not finish",
            ),
            (&newer, TENANT, "connector.configured", "11", ""),
            (
                &newer,
                TENANT,
                "connector.check_failed",
                "12",
                "GitHub refused the token.",
            ),
            (
                &newer,
                OTHER_TENANT,
                "connector.check_failed",
                "11",
                "Another tenant.",
            ),
            (&newer, TENANT, "connector.configured", "", ""),
        ],
    )
    .await;

    assert!(results(&ch, &[]).await.is_empty());
    let read = results(&ch, &["11", "12"]).await;

    let seen: Vec<(&str, &str, &str)> = read
        .iter()
        .map(|result| {
            let reason = match &result.outcome {
                RunOutcome::Configured => "configured",
                RunOutcome::CheckFailed { reason } => reason.as_str(),
            };
            (
                result.instance.tenant_id.as_str(),
                result.revision.as_str(),
                reason,
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (TENANT, "11", "configured"),
            (TENANT, "12", "GitHub refused the token.")
        ]
    );
    truncate(&ch).await;
}
