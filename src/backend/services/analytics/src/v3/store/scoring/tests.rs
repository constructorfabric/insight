use serde_json::json;

use super::maria::{RuleSql, catalog_of};
use super::{EncodedRun, MemoryScoring, ScoringStore, StoreError};
use crate::v3::domain::access::TenantId;

fn encoded(document: &serde_json::Value) -> EncodedRun {
    EncodedRun::encode(document).unwrap_or_else(|error| panic!("{error}"))
}

fn rule_sql(cases: &str) -> RuleSql {
    RuleSql {
        id: uuid::Uuid::now_v7().to_string(),
        source: None,
        field_name: None,
        cases: cases.to_owned(),
        default_role_id: None,
    }
}

#[test]
fn a_rule_row_that_does_not_parse_is_an_error() {
    let broken = catalog_of(Vec::new(), Vec::new(), Some(rule_sql("not json")));
    assert!(matches!(broken, Err(StoreError::Failed)), "{broken:?}");

    let incomplete = catalog_of(
        Vec::new(),
        Vec::new(),
        Some(rule_sql(r#"[{"regex": "^dev"}]"#)),
    );
    assert!(
        matches!(incomplete, Err(StoreError::Failed)),
        "{incomplete:?}"
    );

    let missing = catalog_of(Vec::new(), Vec::new(), None);
    assert!(matches!(missing, Err(StoreError::Failed)), "{missing:?}");
}

#[tokio::test]
async fn a_saved_config_links_its_role_to_the_formula() {
    let store = MemoryScoring::default();
    let role = store
        .create_role("Designer")
        .await
        .unwrap_or_else(|error| panic!("the role is created: {error}"));
    let formula = uuid::Uuid::now_v7();

    store
        .insert_config(role.id, formula, &json!({"name": "first"}), "admin", None)
        .await
        .unwrap_or_else(|error| panic!("the config is saved: {error}"));

    let roles = store
        .list_roles()
        .await
        .unwrap_or_else(|error| panic!("the roles list: {error}"));
    let linked = roles.iter().find(|stored| stored.id == role.id);
    assert_eq!(linked.and_then(|stored| stored.formula_id), Some(formula));
}

async fn role_with_formulas(store: &dyn ScoringStore, formulas: &[uuid::Uuid]) -> uuid::Uuid {
    let role = store
        .create_role(&crate::v3::live_mariadb::unique("Role"))
        .await
        .unwrap_or_else(|error| panic!("the role is created: {error}"));
    for formula in formulas {
        let mut document = serde_json::to_value(crate::v3::domain::scoring::default_formula())
            .unwrap_or_else(|error| panic!("the formula encodes: {error}"));
        document["id"] = json!(formula);
        store
            .insert_config(role.id, *formula, &document, "admin", None)
            .await
            .unwrap_or_else(|error| panic!("the config is saved: {error}"));
    }
    role.id
}

async fn link_of(store: &dyn ScoringStore, role: uuid::Uuid) -> Option<uuid::Uuid> {
    let roles = store
        .list_roles()
        .await
        .unwrap_or_else(|error| panic!("the roles list: {error}"));

    roles
        .iter()
        .find(|stored| stored.id == role)
        .and_then(|stored| stored.formula_id)
}

async fn a_role_links_only_a_formula_stored_for_it(store: &dyn ScoringStore) {
    use crate::v3::store::scoring_catalog::FormulaLink;

    let own = uuid::Uuid::now_v7();
    let foreign = uuid::Uuid::now_v7();
    let role = role_with_formulas(store, &[own]).await;
    role_with_formulas(store, &[foreign]).await;

    for (case, formula) in [
        ("a formula nobody saved", uuid::Uuid::now_v7()),
        ("a formula of another role", foreign),
    ] {
        let refused = store
            .update_role(role, None, FormulaLink::Set(Some(formula)))
            .await;
        assert!(
            matches!(refused, Err(StoreError::UnknownFormula)),
            "should refuse {case}: {refused:?}"
        );
    }
    assert_eq!(link_of(store, role).await, Some(own));
    let no_role = store
        .update_role(uuid::Uuid::now_v7(), None, FormulaLink::Set(Some(own)))
        .await;
    assert!(matches!(no_role, Err(StoreError::Missing)), "{no_role:?}");

    let cleared = store.update_role(role, None, FormulaLink::Set(None)).await;
    assert!(cleared.is_ok(), "{cleared:?}");
    assert_eq!(link_of(store, role).await, None);

    let linked = store
        .update_role(role, None, FormulaLink::Set(Some(own)))
        .await;
    assert!(linked.is_ok(), "{linked:?}");
    assert_eq!(link_of(store, role).await, Some(own));
}

async fn the_linked_config_is_the_latest_version_of_that_formula(store: &dyn ScoringStore) {
    let earlier = uuid::Uuid::now_v7();
    let later = uuid::Uuid::now_v7();
    let role = role_with_formulas(store, &[earlier, earlier, later]).await;

    let mut versions = Vec::new();
    for formula in [earlier, later, uuid::Uuid::now_v7()] {
        let linked = store
            .linked_config(role, formula)
            .await
            .unwrap_or_else(|error| panic!("the config reads: {error}"));
        versions.push(linked.map(|config| config.version));
    }

    assert_eq!(versions, [Some(2), Some(3), None]);
}

#[tokio::test]
async fn a_role_links_only_a_formula_stored_for_it_in_memory() {
    a_role_links_only_a_formula_stored_for_it(&MemoryScoring::default()).await;
}

#[tokio::test]
async fn the_linked_config_is_the_latest_version_of_that_formula_in_memory() {
    the_linked_config_is_the_latest_version_of_that_formula(&MemoryScoring::default()).await;
}

#[tokio::test]
async fn a_role_links_only_a_formula_stored_for_it_in_mariadb() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;

    a_role_links_only_a_formula_stored_for_it(&super::MariaScoring::new(db, 90, TenantId::TEST))
        .await;
}

#[tokio::test]
async fn the_linked_config_is_the_latest_version_of_that_formula_in_mariadb() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;

    the_linked_config_is_the_latest_version_of_that_formula(&super::MariaScoring::new(
        db,
        90,
        TenantId::TEST,
    ))
    .await;
}

#[tokio::test]
async fn a_rejected_config_leaves_the_role_link_alone() {
    let store = MemoryScoring::default();
    let first = uuid::Uuid::now_v7();
    let role = store
        .create_role("Designer")
        .await
        .unwrap_or_else(|error| panic!("the role is created: {error}"));
    store
        .insert_config(role.id, first, &json!({"name": "first"}), "admin", None)
        .await
        .unwrap_or_else(|error| panic!("the config is saved: {error}"));

    let result = store
        .insert_config(
            role.id,
            uuid::Uuid::now_v7(),
            &json!({"name": "late"}),
            "admin",
            Some(7),
        )
        .await;

    assert!(result.is_err());
    let roles = store
        .list_roles()
        .await
        .unwrap_or_else(|error| panic!("the roles list: {error}"));
    let linked = roles.iter().find(|stored| stored.id == role.id);
    assert_eq!(linked.and_then(|stored| stored.formula_id), Some(first));
}

#[tokio::test]
async fn a_new_config_does_not_replace_the_previous_one() {
    let store = MemoryScoring::default();
    let first = json!({"name": "first"});
    let second = json!({"name": "second"});

    let role = uuid::Uuid::nil();
    let one = store
        .insert_config(role, uuid::Uuid::now_v7(), &first, "admin", None)
        .await
        .unwrap_or(0);
    let two = store
        .insert_config(role, uuid::Uuid::now_v7(), &second, "admin", Some(one))
        .await
        .unwrap_or(0);
    let kept = store.config(role, one).await.unwrap_or(None);

    assert_eq!(one, 1);
    assert_eq!(two, 2);
    assert_eq!(kept.map(|config| config.document), Some(first));
}

#[tokio::test]
async fn a_new_run_does_not_replace_the_previous_one() {
    let store = MemoryScoring::default();
    store
        .insert_run("run-1", &encoded(&json!({"n": 1})), "admin")
        .await
        .unwrap_or(());
    store
        .insert_run("run-2", &encoded(&json!({"n": 2})), "admin")
        .await
        .unwrap_or(());

    let latest = store.latest_run().await.unwrap_or(None);

    assert_eq!(latest.map(|run| run.id), Some("run-2".to_owned()));
}

#[tokio::test]
async fn insert_run_keeps_the_newest_runs() {
    let store = MemoryScoring::keeping(2, TenantId::TEST);

    for id in ["run-1", "run-2", "run-3"] {
        store
            .insert_run(id, &encoded(&json!({"id": id})), "admin")
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }

    let kept: Vec<String> = store.lock().runs.iter().map(|run| run.id.clone()).collect();
    assert_eq!(kept, ["run-2", "run-3"]);
}

#[tokio::test]
async fn the_store_has_a_run_only_once_one_is_stored() {
    let store = MemoryScoring::default();
    let before = store
        .has_run()
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    store
        .insert_run("run-1", &encoded(&json!({"n": 1})), "admin")
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    let after = store
        .has_run()
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(!before);
    assert!(after);
}

fn day(year: i32, month: u32, day_of_month: u32) -> chrono::NaiveDate {
    chrono::NaiveDate::from_ymd_opt(year, month, day_of_month)
        .unwrap_or_else(|| panic!("date {year}-{month}-{day_of_month}"))
}

fn open_main<'a>(
    rows: &'a [crate::v3::domain::scoring::roles::PersonRole],
    person: &str,
) -> Vec<&'a crate::v3::domain::scoring::roles::PersonRole> {
    rows.iter()
        .filter(|row| {
            row.person_id == person
                && row.kind == crate::v3::domain::scoring::roles::RoleKind::Main
                && row.valid_to.is_none()
        })
        .collect()
}

#[tokio::test]
async fn deleting_a_role_closes_its_assignments_and_blocks_the_rule() {
    let store = MemoryScoring::default();
    let ic = store
        .create_role("Engineer")
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let manager = store
        .create_role("Lead")
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let on = day(2026, 8, 1);
    store
        .set_main("ada", Some(ic.id), on)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    store
        .set_main("bea", Some(manager.id), on)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    store
        .add_additional("bea", ic.id, on)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let mut rule = store.rule().await.unwrap_or_else(|error| panic!("{error}"));
    rule.cases = vec![
        crate::v3::domain::scoring::roles::RoleCase {
            regex: "eng".to_owned(),
            role_id: ic.id,
        },
        crate::v3::domain::scoring::roles::RoleCase {
            regex: "lead".to_owned(),
            role_id: manager.id,
        },
    ];
    rule.default_role_id = Some(ic.id);
    store
        .save_rule(&rule)
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    let renamed = store
        .update_role(
            ic.id,
            Some("Individual"),
            crate::v3::store::scoring_catalog::FormulaLink::Set(None),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(renamed.name, "Individual");
    assert_eq!(
        open_main(&store.assignments().await.unwrap_or_default(), "ada").len(),
        1
    );

    store
        .delete_role(ic.id, day(2026, 8, 2))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let roles = store.list_roles().await.unwrap_or_default();
    assert!(roles.iter().all(|role| role.id != ic.id));
    let rows = store.assignments().await.unwrap_or_default();
    let ada = open_main(&rows, "ada");
    assert_eq!(ada.len(), 1);
    assert_eq!(ada[0].role_id, None);
    assert_eq!(
        ada[0].source,
        crate::v3::domain::scoring::roles::RoleSource::Admin
    );
    assert!(rows.iter().any(|row| {
        row.person_id == "bea"
            && row.kind == crate::v3::domain::scoring::roles::RoleKind::Additional
            && row.valid_to == Some(day(2026, 8, 2))
    }));
    assert_eq!(open_main(&rows, "bea")[0].role_id, Some(manager.id));
    let rule = store.rule().await.unwrap_or_else(|error| panic!("{error}"));
    assert!(rule.cases.iter().all(|case| case.role_id != ic.id));
    assert_eq!(rule.default_role_id, None);

    let people = vec![crate::v3::domain::scoring::roles::PersonField {
        person_id: "ada".to_owned(),
        value: Some("Engineer".to_owned()),
    }];
    let admin = vec![crate::v3::domain::scoring::roles::AdminMain {
        person_id: "ada".to_owned(),
        role_id: None,
    }];
    let resolved = crate::v3::domain::scoring::roles::resolve_main_roles(&rule, &people, &admin)
        .unwrap_or_default();
    assert_eq!(resolved[0].role_id, None);
    assert_eq!(
        resolved[0].source,
        Some(crate::v3::domain::scoring::roles::RoleSource::Admin)
    );
}

#[tokio::test]
async fn a_second_main_role_closes_the_first_row() {
    let store = MemoryScoring::default();
    let ic = store
        .create_role("Engineer")
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let manager = store
        .create_role("Lead")
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    store
        .set_main("ada", Some(ic.id), day(2026, 1, 1))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    store
        .set_main("ada", Some(manager.id), day(2026, 2, 1))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let rows = store.assignments().await.unwrap_or_default();
    let open = open_main(&rows, "ada");
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].role_id, Some(manager.id));
    assert_eq!(
        rows.iter()
            .filter(|row| row.kind == crate::v3::domain::scoring::roles::RoleKind::Main)
            .count(),
        2
    );
}

#[tokio::test]
async fn an_admin_main_role_after_the_first_run_starts_on_its_date() {
    let store = MemoryScoring::default();
    let ic = store
        .create_role("Engineer")
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    store
        .set_main("ada", Some(ic.id), day(2026, 1, 1))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    store
        .insert_run("run-1", &encoded(&json!({"n": 1})), "admin")
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    store
        .set_main("bea", Some(ic.id), day(2026, 2, 1))
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    let rows = store.assignments().await.unwrap_or_default();
    assert_eq!(open_main(&rows, "ada")[0].valid_from, None);
    assert_eq!(open_main(&rows, "bea")[0].valid_from, Some(day(2026, 2, 1)));
}

#[tokio::test]
async fn deleting_a_role_commits_the_close_and_the_rule_together() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let store = super::MariaScoring::new(db, 90, TenantId::TEST);
    let created = store
        .create_role("Probe role")
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let on = day(2026, 8, 1);
    store
        .set_main("probe-person", Some(created.id), on)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    store
        .add_additional("probe-person", created.id, on)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let mut rule = store.rule().await.unwrap_or_else(|error| panic!("{error}"));
    rule.cases
        .push(crate::v3::domain::scoring::roles::RoleCase {
            regex: "probe-only".to_owned(),
            role_id: created.id,
        });
    if rule.default_role_id.is_none() {
        rule.default_role_id = Some(created.id);
    }
    let previous_default = rule.default_role_id;
    store
        .save_rule(&rule)
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    store
        .delete_role(created.id, day(2026, 8, 2))
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    let roles = store.list_roles().await.unwrap_or_default();
    assert!(roles.iter().all(|role| role.id != created.id));
    let rows = store.assignments().await.unwrap_or_default();
    let open = open_main(&rows, "probe-person");
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].role_id, None);
    assert!(rows.iter().any(|row| {
        row.person_id == "probe-person"
            && row.kind == crate::v3::domain::scoring::roles::RoleKind::Additional
            && row.valid_to == Some(day(2026, 8, 2))
    }));
    let rule = store.rule().await.unwrap_or_else(|error| panic!("{error}"));
    assert!(rule.cases.iter().all(|case| case.role_id != created.id));
    if previous_default == Some(created.id) {
        assert_eq!(rule.default_role_id, None);
    }
}

#[tokio::test]
async fn insert_run_keeps_the_newest_runs_in_mariadb() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let store = super::MariaScoring::new(db.clone(), 2, TenantId::TEST);
    let ids: Vec<String> = (0..3)
        .map(|_| crate::v3::live_mariadb::unique("run"))
        .collect();

    for id in &ids {
        store
            .insert_run(id, &encoded(&json!({"id": id})), "admin")
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }

    let rows = sea_orm::ConnectionTrait::query_all_raw(
        &db,
        crate::v3::store::bound(
            TenantId::TEST,
            sea_orm::Statement::from_string(
                sea_orm::DbBackend::MySql,
                "SELECT id FROM scoring_role_run WHERE insight_tenant_id = {tenant}".to_owned(),
            ),
        ),
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
    let stored: Vec<String> = rows
        .iter()
        .filter_map(|row| row.try_get::<String>("", "id").ok())
        .collect();
    assert_eq!(stored.len(), 2, "{stored:?}");
    assert!(!stored.contains(&ids[0]));
    assert!(stored.contains(&ids[1]));
    assert!(stored.contains(&ids[2]));
    let latest = store
        .latest_run()
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(latest.map(|run| run.id), Some(ids[2].clone()));
}

#[tokio::test]
async fn a_main_role_set_after_a_stored_run_starts_on_its_date() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let store = super::MariaScoring::new(db, 90, TenantId::TEST);
    let role = store
        .create_role(&crate::v3::live_mariadb::unique("Role"))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let person = uuid::Uuid::now_v7().to_string();

    store
        .insert_run(
            &crate::v3::live_mariadb::unique("run"),
            &encoded(&json!({"n": 1})),
            "admin",
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    store
        .set_main(&person, Some(role.id), day(2026, 2, 1))
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    let has_run = store
        .has_run()
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let rows = store.assignments().await.unwrap_or_default();
    assert!(has_run);
    assert_eq!(
        open_main(&rows, &person)[0].valid_from,
        Some(day(2026, 2, 1))
    );
}

#[tokio::test]
async fn a_stored_config_links_its_role_and_a_conflict_leaves_the_link() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let store = super::MariaScoring::new(db, 90, TenantId::TEST);
    let role = store
        .create_role(&crate::v3::live_mariadb::unique("Role"))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let first = uuid::Uuid::now_v7();
    let formula = serde_json::to_value(crate::v3::domain::scoring::default_formula())
        .unwrap_or_else(|error| panic!("{error}"));

    store
        .insert_config(role.id, first, &formula, "admin", None)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let late = store
        .insert_config(role.id, uuid::Uuid::now_v7(), &formula, "admin", Some(7))
        .await;

    assert!(matches!(late, Err(super::StoreError::Conflict)), "{late:?}");
    let roles = store
        .list_roles()
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let linked = roles
        .iter()
        .find(|stored| stored.id == role.id)
        .and_then(|stored| stored.formula_id);
    assert_eq!(linked, Some(first));
}
