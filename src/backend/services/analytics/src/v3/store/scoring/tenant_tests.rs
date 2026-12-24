use std::sync::Arc;
use std::time::Duration;

use chrono::NaiveDate;
use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use serde_json::json;
use uuid::Uuid;

use super::{EncodedRun, MariaScoring, MemoryScoring, ScoringStore, StoreError};
use crate::v3::domain::access::TenantId;
use crate::v3::domain::scoring::roles::{MainRoleRule, PersonRole, RoleCase, RoleKind};
use crate::v3::domain::scoring::{IC_ROLE_ID, MANAGER_ROLE_ID};
use crate::v3::store::Tenants;
use crate::v3::store::scoring_catalog::{Catalog, FormulaLink, RoleRecord, builtin_roles};

const PERSON: &str = "ada";
const SHARED_NAME: &str = "Shared";
const UNBLOCKED_WITHIN: Duration = Duration::from_secs(5);

fn day(month: u32, day_of_month: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, month, day_of_month)
        .unwrap_or_else(|| panic!("date 2026-{month}-{day_of_month}"))
}

fn tenant() -> TenantId {
    TenantId::new(Uuid::now_v7()).unwrap_or_else(|| panic!("a v7 id is not nil"))
}

fn ok<T, E: std::fmt::Debug>(result: Result<T, E>, what: &str) -> T {
    result.unwrap_or_else(|error| panic!("{what}: {error:?}"))
}

async fn store_run(store: &dyn ScoringStore, id: &str) {
    let document = ok(EncodedRun::encode(&json!({"id": id})), "the run encodes");
    ok(
        store.insert_run(id, &document, "admin").await,
        "the run is stored",
    );
}

async fn role_named(store: &dyn ScoringStore, name: &str) -> Option<RoleRecord> {
    ok(store.list_roles().await, "the roles list")
        .into_iter()
        .find(|role| role.name == name)
}

async fn rows(store: &dyn ScoringStore) -> Vec<PersonRole> {
    ok(store.assignments().await, "the rows load")
}

struct Seen {
    roles: Vec<RoleRecord>,
    rows: Vec<PersonRole>,
    rule: MainRoleRule,
    configs: usize,
    latest_run: Option<String>,
}

async fn seen(store: &dyn ScoringStore, role: Uuid) -> Seen {
    let mut roles = ok(store.list_roles().await, "the roles list");
    roles.sort_by_key(|role| role.id);
    let mut rows = rows(store).await;
    rows.sort_by_key(|row| row.id);

    Seen {
        roles,
        rows,
        rule: ok(store.rule().await, "the rule loads"),
        configs: ok(store.list_configs(role).await, "the configs list").len(),
        latest_run: ok(store.latest_run().await, "the run loads").map(|run| run.id),
    }
}

fn assert_same(before: &Seen, after: &Seen) {
    assert_eq!(before.roles, after.roles, "the roles");
    assert_eq!(before.rows, after.rows, "the rows");
    assert_eq!(before.rule, after.rule, "the rule");
    assert_eq!(before.configs, after.configs, "the configs");
    assert_eq!(before.latest_run, after.latest_run, "the latest run");
}

struct History {
    custom: RoleRecord,
    formula: Uuid,
    document: serde_json::Value,
    rule: MainRoleRule,
    before: Seen,
}

/// Both stores keep two runs.
async fn a_history(a: &dyn ScoringStore, b: &dyn ScoringStore) -> History {
    store_run(b, "b-run").await;
    let custom = ok(a.create_role(SHARED_NAME).await, "A creates its role");
    let formula = Uuid::now_v7();
    let mut document = ok(
        serde_json::to_value(crate::v3::domain::scoring::default_formula()),
        "the formula encodes",
    );
    document["id"] = json!(formula);
    ok(
        a.insert_config(custom.id, formula, &document, "admin", None)
            .await,
        "A saves a config",
    );
    ok(
        a.set_main(PERSON, Some(custom.id), day(1, 5)).await,
        "A sets a main role",
    );
    ok(
        a.add_additional(PERSON, IC_ROLE_ID, day(1, 5)).await,
        "A adds a built-in role",
    );
    let mut rule = ok(a.rule().await, "A's rule loads");
    rule.cases = vec![RoleCase {
        regex: "lead".to_owned(),
        role_id: custom.id,
    }];
    rule.default_role_id = Some(custom.id);
    ok(a.save_rule(&rule).await, "A saves its rule");
    for id in ["a-run-1", "a-run-2", "a-run-3"] {
        store_run(a, id).await;
    }
    let before = seen(a, custom.id).await;

    History {
        custom,
        formula,
        document,
        rule,
        before,
    }
}

async fn b_sees_none_of_a(b: &dyn ScoringStore, history: &History) {
    let History {
        custom,
        formula,
        before,
        ..
    } = history;
    let builtin_ids: Vec<Uuid> = builtin_roles().iter().map(|role| role.id).collect();
    let b_roles: Vec<Uuid> = ok(b.list_roles().await, "B's roles list")
        .iter()
        .map(|role| role.id)
        .collect();
    assert_eq!(b_roles, builtin_ids, "B sees the built-in roles only");
    assert!(
        builtin_ids
            .iter()
            .all(|id| before.roles.iter().any(|role| role.id == *id)),
        "A sees the built-in roles: {:?}",
        before.roles
    );
    assert_eq!(ok(b.config(custom.id, 1).await, "B reads a config"), None);
    assert_eq!(ok(b.latest_config(custom.id).await, "B reads"), None);
    assert_eq!(
        ok(b.linked_config(custom.id, *formula).await, "B reads"),
        None
    );
    assert_eq!(ok(b.list_configs(custom.id).await, "B lists").len(), 0);
    assert_eq!(rows(b).await, Vec::new());
    assert_eq!(ok(b.open_assignments().await, "B reads"), Vec::new());
    assert_eq!(
        ok(b.open_assignments_of(PERSON).await, "B reads"),
        Vec::new()
    );
    assert_eq!(
        ok(b.person_assignments(PERSON).await, "B reads"),
        Vec::new()
    );
    assert_eq!(
        ok(b.rule().await, "B's rule loads"),
        Catalog::default().rule,
        "B keeps the seed rule"
    );
    assert_eq!(
        ok(b.latest_run().await, "B's run loads").map(|run| run.id),
        Some("b-run".to_owned()),
        "A's retention keeps B's run"
    );
}

async fn b_changes_none_of_a(
    a: &dyn ScoringStore,
    b: &dyn ScoringStore,
    history: &History,
) -> RoleRecord {
    let History {
        custom,
        formula,
        document,
        rule,
        before,
    } = history;
    let renamed = b
        .update_role(custom.id, Some("Taken"), FormulaLink::Unchanged)
        .await;
    let linked = b
        .update_role(custom.id, None, FormulaLink::Set(Some(*formula)))
        .await;
    let deleted = b.delete_role(custom.id, day(2, 1)).await;
    let main = b.set_main(PERSON, Some(custom.id), day(2, 1)).await;
    let added = b.add_additional(PERSON, custom.id, day(2, 1)).await;
    let removed = b.remove_additional(PERSON, IC_ROLE_ID, day(2, 1)).await;
    let cleared = b.clear_main(PERSON).await;
    let versioned = b
        .insert_config(custom.id, *formula, document, "admin", Some(1))
        .await;
    assert!(matches!(renamed, Err(StoreError::Missing)), "{renamed:?}");
    assert!(matches!(linked, Err(StoreError::Missing)), "{linked:?}");
    assert!(matches!(deleted, Err(StoreError::Missing)), "{deleted:?}");
    assert!(matches!(main, Err(StoreError::Missing)), "{main:?}");
    assert!(matches!(added, Err(StoreError::Missing)), "{added:?}");
    assert!(matches!(removed, Err(StoreError::Missing)), "{removed:?}");
    assert!(matches!(cleared, Ok(false)), "{cleared:?}");
    assert!(
        matches!(versioned, Err(StoreError::Conflict)),
        "{versioned:?}"
    );

    let b_custom = ok(b.create_role(SHARED_NAME).await, "B reuses A's role name");
    let b_builtin_name = b.create_role("IC").await;
    ok(
        b.set_main(PERSON, Some(MANAGER_ROLE_ID), day(2, 1)).await,
        "B sets its own main role",
    );
    ok(
        b.save_rule(&MainRoleRule {
            default_role_id: Some(MANAGER_ROLE_ID),
            ..Catalog::default().rule
        })
        .await,
        "B saves its rule",
    );
    ok(
        b.delete_role(IC_ROLE_ID, day(2, 1)).await,
        "B deletes its built-in IC",
    );
    store_run(b, "b-run-2").await;

    assert_ne!(b_custom.id, custom.id);
    assert!(
        matches!(b_builtin_name, Err(StoreError::NameTaken)),
        "B holds the built-in IC: {b_builtin_name:?}"
    );
    assert_same(before, &seen(a, custom.id).await);
    let a_rows: Vec<(Option<Uuid>, RoleKind, bool)> = before
        .rows
        .iter()
        .map(|row| (row.role_id, row.kind, row.valid_to.is_none()))
        .collect();
    assert!(
        a_rows.contains(&(Some(custom.id), RoleKind::Main, true))
            && a_rows.contains(&(Some(IC_ROLE_ID), RoleKind::Additional, true)),
        "{a_rows:?}"
    );
    assert_eq!(&before.rule, rule);
    assert_eq!(before.configs, 1);
    assert_eq!(before.latest_run.as_deref(), Some("a-run-3"));

    b_custom
}

async fn tenants_do_not_see_or_change_each_others_rows(a: &dyn ScoringStore, b: &dyn ScoringStore) {
    let history = a_history(a, b).await;
    b_sees_none_of_a(b, &history).await;
    let b_custom = b_changes_none_of_a(a, b, &history).await;
    let custom = history.custom;

    ok(
        a.delete_role(MANAGER_ROLE_ID, day(3, 1)).await,
        "A deletes its built-in Manager",
    );
    let a_manager = ok(a.create_role("Manager").await, "A names a role Manager");
    assert_ne!(a_manager.id, MANAGER_ROLE_ID);
    assert_eq!(
        role_named(b, "Manager").await.map(|role| role.id),
        Some(MANAGER_ROLE_ID),
        "B keeps its built-in Manager"
    );
    assert_eq!(
        role_named(a, "IC").await.map(|role| role.id),
        Some(IC_ROLE_ID),
        "A keeps its built-in IC"
    );
    assert_eq!(role_named(b, "IC").await, None, "B deleted its IC");
    assert_eq!(
        role_named(b, SHARED_NAME).await.map(|role| role.id),
        Some(b_custom.id)
    );
    assert_eq!(
        role_named(a, SHARED_NAME).await.map(|role| role.id),
        Some(custom.id)
    );
}

#[tokio::test]
async fn tenants_do_not_see_or_change_each_others_rows_in_memory() {
    let root = MemoryScoring::keeping(2, TenantId::TEST);
    let a = root.of(tenant());
    let b = root.of(tenant());

    tenants_do_not_see_or_change_each_others_rows(a.as_ref(), b.as_ref()).await;
}

#[tokio::test]
async fn tenants_do_not_see_or_change_each_others_rows_in_mariadb() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let (first, second) = (tenant(), tenant());
    let root = MariaScoring::new(db.clone(), 2, TenantId::TEST);
    let a: Arc<dyn ScoringStore> = root.of(first);
    let b: Arc<dyn ScoringStore> = root.of(second);

    tenants_do_not_see_or_change_each_others_rows(a.as_ref(), b.as_ref()).await;

    let fresh = MariaScoring::new(db, 2, second);
    let ic = ok(
        fresh.latest_config(IC_ROLE_ID).await,
        "B's IC formula reads",
    );
    assert_eq!(
        ic.map(|config| config.version),
        Some(1),
        "B holds the IC formula"
    );
    assert_eq!(
        role_named(&fresh, "IC").await,
        None,
        "a seeded tenant does not get a deleted built-in back"
    );
}

async fn seed_rules_held(db: &sea_orm::DatabaseConnection, tenant: TenantId) -> usize {
    let held = ok(
        db.query_all_raw(crate::v3::store::bound(
            tenant,
            Statement::from_sql_and_values(
                DbBackend::MySql,
                "SELECT id FROM scoring_main_role_rule WHERE insight_tenant_id = {tenant}",
                [],
            ),
        ))
        .await,
        "the rule rows read",
    );

    held.len()
}

#[tokio::test]
async fn every_view_of_a_tenant_remembers_that_it_is_seeded() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let (first, second) = (tenant(), tenant());
    let tenants = MariaScoring::tenants(db.clone(), 90);
    ok(
        tenants.of(first).latest_config(IC_ROLE_ID).await,
        "A is seeded",
    );
    ok(
        db.execute_raw(crate::v3::store::bound(
            first,
            Statement::from_sql_and_values(
                DbBackend::MySql,
                "DELETE FROM scoring_main_role_rule WHERE insight_tenant_id = {tenant}",
                [],
            ),
        ))
        .await,
        "A's seed rule is deleted",
    );

    ok(
        tenants.of(first).latest_config(IC_ROLE_ID).await,
        "A's roles read again",
    );
    ok(
        tenants.of(second).latest_config(IC_ROLE_ID).await,
        "B is seeded",
    );

    assert_eq!(
        seed_rules_held(&db, first).await,
        0,
        "a new view of a seeded tenant does not seed it again"
    );
    assert_eq!(
        seed_rules_held(&db, second).await,
        1,
        "another tenant is still seeded once"
    );
}

#[tokio::test]
async fn a_write_does_not_wait_for_another_tenants_rule_lock() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let (first, second) = (tenant(), tenant());
    let a = MariaScoring::new(db.clone(), 90, first);
    let b = MariaScoring::new(db.clone(), 90, second);
    ok(a.rule().await, "A is seeded");
    ok(b.rule().await, "B is seeded");
    let held = ok(db.begin().await, "the holding transaction begins");
    ok(
        held.execute_raw(crate::v3::store::bound(
            first,
            Statement::from_sql_and_values(
                DbBackend::MySql,
                "SELECT id FROM scoring_main_role_rule
                 WHERE insight_tenant_id = {tenant} FOR UPDATE",
                [],
            ),
        ))
        .await,
        "A's rule is locked",
    );

    let created = tokio::time::timeout(UNBLOCKED_WITHIN, b.create_role(SHARED_NAME)).await;
    let changed = tokio::time::timeout(
        UNBLOCKED_WITHIN,
        b.set_main(PERSON, Some(IC_ROLE_ID), day(1, 5)),
    )
    .await;

    let _ = held.rollback().await;
    assert!(matches!(created, Ok(Ok(_))), "{created:?}");
    assert!(matches!(changed, Ok(Ok(()))), "{changed:?}");
}
