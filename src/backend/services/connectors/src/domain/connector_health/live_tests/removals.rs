use std::collections::HashSet;

use super::super::model::InstanceKey;
use super::{MIGRATION, TENANT, apply_migration, client_or_skip, health};

const REMOVALS_MIGRATION: &str = include_str!(
    "../../../../../../../ingestion/scripts/migrations/20261222000000_connector-removals.sql"
);

const OTHER_TENANT: &str = "00000000-0000-0000-0000-00000004438e";

#[tokio::test]
#[ignore = "needs a live ClickHouse"]
async fn a_removal_counts_for_its_own_tenant_until_reconcile_clears_it() {
    let Some(ch) = client_or_skip() else { return };
    let _guard = crate::test_support::SYNC_EVENTS_LOCK.lock().await;
    for statement in [
        "CREATE DATABASE IF NOT EXISTS ingestion_history",
        "DROP TABLE IF EXISTS ingestion_history.connector_removals",
    ] {
        ch.system_query(statement)
            .execute()
            .await
            .expect("prepare the removals");
    }
    apply_migration(&ch, MIGRATION).await;
    let without_table = health(&ch).await.expect("read without the table");

    apply_migration(&ch, REMOVALS_MIGRATION).await;
    let values = [
        (TENANT, "removed", true, 1),
        (TENANT, "cleared", true, 1),
        (TENANT, "cleared", false, 2),
        (OTHER_TENANT, "other", true, 1),
    ]
    .map(|(tenant, source_id, removed, version)| {
        format!("('{tenant}', 'github', '{source_id}', {removed}, now64(3), NULL, {version})")
    })
    .join(", ");
    ch.system_query(&format!(
        "INSERT INTO ingestion_history.connector_removals VALUES {values}"
    ))
    .execute()
    .await
    .expect("insert removals");
    let facts = health(&ch).await.expect("read with the table");

    let expected = InstanceKey {
        connector: "github".to_owned(),
        tenant_id: TENANT.to_owned(),
        source_id: "removed".to_owned(),
    };
    assert_eq!(without_table.removed, HashSet::new());
    assert_eq!(facts.removed, HashSet::from([expected]));
    ch.system_query("DROP TABLE ingestion_history.connector_removals")
        .execute()
        .await
        .expect("drop the removals");
}
