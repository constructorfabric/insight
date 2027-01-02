use std::sync::Arc;

use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::v3::live_mariadb::{database_or_skip, unique};
use crate::v3::store::Tenants as _;

#[test]
fn a_row_is_read_and_held_by_name_and_never_interpolates_it() {
    for statement in [SELECT_ROW, SELECT_ROW_HELD] {
        assert!(
            statement.contains("WHERE insight_tenant_id = {tenant} AND name = ?"),
            "{statement}"
        );
        assert!(statement.contains("FROM datasets"), "{statement}");
    }

    assert!(!SELECT_ROW.contains("FOR UPDATE"));
    assert!(SELECT_ROW_HELD.ends_with("FOR UPDATE"));
}

#[test]
fn claiming_a_name_is_an_insert_that_a_second_writer_loses() {
    assert!(
        CLAIM_NAME.starts_with("INSERT INTO datasets (insight_tenant_id, name,"),
        "{CLAIM_NAME}"
    );
    assert!(CLAIM_NAME.contains("VALUES ({tenant}, ?,"), "{CLAIM_NAME}");
    assert!(!CLAIM_NAME.contains("ON DUPLICATE KEY"), "{CLAIM_NAME}");
}

#[test]
fn taking_an_operation_writes_the_state_the_token_and_the_lease_together() {
    for column in [
        "state = ?",
        "operation = ?",
        "operation_token = ?",
        "lease_until = ?",
    ] {
        assert!(TAKE_OPERATION.contains(column), "{column} is not written");
    }
    assert!(
        TAKE_OPERATION.contains("WHERE insight_tenant_id = {tenant} AND name = ?"),
        "{TAKE_OPERATION}"
    );
}

#[test]
fn the_lease_clock_is_the_stores_own() {
    assert!(NOW.contains("UTC_TIMESTAMP(6)"), "{NOW}");
}

#[test]
fn every_statement_on_the_table_is_bound_to_the_tenant() {
    for statement in [
        SELECT_ROW,
        SELECT_ROW_HELD,
        SELECT_NAMES,
        PAGE_ROWS,
        COUNT_MATCHES,
        TAKE_OPERATION,
        TAKE_REMOVAL,
        RECORD_TABLE,
        MARK_READY,
        DELETE_ROW,
        REPLACE_BODY,
    ] {
        assert!(
            statement.contains("WHERE insight_tenant_id = {tenant}"),
            "{statement}"
        );
    }
}

fn tenant() -> TenantId {
    TenantId::new(Uuid::now_v7()).unwrap_or_else(|| panic!("a v7 UUID is not nil"))
}

fn declared(field: &str) -> Value {
    json!({ "fields": [{ "name": field, "path": field, "type": "string" }] })
}

/// A tenant creates, readies, replaces and removes its own dataset under a
/// name another tenant holds.
async fn lives_apart(theirs: &dyn Datasets, name: &DefinitionId, named: &str) {
    let own = theirs
        .take_create(name, &declared("hour"))
        .await
        .unwrap_or_else(|error| panic!("the same name is free in another tenant: {error}"))
        .attempt();
    for finish in [
        Finish::Provisioned(format!("{named}_theirs")),
        Finish::Ready,
    ] {
        assert_eq!(
            theirs
                .finish(name, &own.token, finish)
                .await
                .unwrap_or_else(|error| panic!("{error}")),
            Owning::Held
        );
    }
    assert_eq!(
        theirs
            .replace(name, &declared("minute"))
            .await
            .unwrap_or_else(|error| panic!("{error}")),
        Replaced::Done
    );
    let removal = theirs
        .take_remove(name)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(removal.table, Some(format!("{named}_theirs")));
    assert_eq!(
        theirs
            .finish(name, &removal.token, Finish::Removed)
            .await
            .unwrap_or_else(|error| panic!("{error}")),
        Owning::Held
    );
    assert!(
        theirs
            .get(name)
            .await
            .unwrap_or_else(|error| panic!("{error}"))
            .is_none()
    );
}

#[tokio::test]
async fn a_tenant_never_reads_or_writes_another_tenants_dataset_of_the_same_name() {
    let Some(db) = database_or_skip().await else {
        return;
    };
    let all = MariaDatasets::new(db, Lease::default(), tenant());
    let ours: Arc<dyn Datasets> = all.of(tenant());
    let theirs: Arc<dyn Datasets> = all.of(tenant());
    let named = unique("ds");
    let name = DefinitionId::parse(&named).unwrap_or_else(|error| panic!("{error}"));
    let first = Page::parse(None, None).unwrap_or_else(|error| panic!("{error}"));

    let created = ours
        .take_create(&name, &declared("day"))
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .attempt();
    for finish in [Finish::Provisioned(format!("{named}_ours")), Finish::Ready] {
        assert_eq!(
            ours.finish(&name, &created.token, finish)
                .await
                .unwrap_or_else(|error| panic!("{error}")),
            Owning::Held
        );
    }
    let before = ours
        .get(&name)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("our dataset stands"));

    assert!(
        theirs
            .get(&name)
            .await
            .unwrap_or_else(|error| panic!("{error}"))
            .is_none()
    );
    assert!(
        !theirs
            .list()
            .await
            .unwrap_or_else(|error| panic!("{error}"))
            .contains(&named)
    );
    let page = theirs
        .page(&named, first)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(page.total, 0);
    assert!(page.datasets.is_empty());

    assert_eq!(
        theirs
            .replace(&name, &declared("stolen"))
            .await
            .unwrap_or_else(|error| panic!("{error}")),
        Replaced::Gone
    );
    let refused = theirs.take_remove(&name).await;
    assert!(
        matches!(refused, Err(DatasetStoreError::Refused(Refused::Gone))),
        "{refused:?}"
    );
    for finish in [
        Finish::Provisioned(format!("{named}_stolen")),
        Finish::Ready,
        Finish::Removed,
    ] {
        assert_eq!(
            theirs
                .finish(&name, &created.token, finish)
                .await
                .unwrap_or_else(|error| panic!("{error}")),
            Owning::Lost
        );
    }

    lives_apart(theirs.as_ref(), &name, &named).await;

    let after = ours
        .get(&name)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("our dataset outlives theirs"));
    assert_eq!(after.state, DatasetState::Ready);
    assert_eq!(after.declaration, declared("day"));
    assert_eq!(after.physical_table, Some(format!("{named}_ours")));
    assert!(after.held.is_none());
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(
        ours.page(&named, first)
            .await
            .unwrap_or_else(|error| panic!("{error}"))
            .total,
        1
    );

    let cleanup = ours
        .take_remove(&name)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    ours.finish(&name, &cleanup.token, Finish::Removed)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}
