use std::time::Duration;

use chrono::NaiveDate;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use serde_json::json;
use uuid::Uuid;

use super::changes::catalog_changes;
use super::{EncodedRun, MariaScoring, MemoryScoring, NewRun, ScoringStore, StoreError};
use crate::v3::domain::access::TenantId;
use crate::v3::domain::scoring::roles::{PersonRole, ResolvedMain, RoleKind};
use crate::v3::store::bound;

const UNBLOCKED_WITHIN: Duration = Duration::from_secs(5);
const STILL_WAITING_AFTER: Duration = Duration::from_millis(500);

fn day(month: u32, day_of_month: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, month, day_of_month)
        .unwrap_or_else(|| panic!("date 2026-{month}-{day_of_month}"))
}

fn person() -> String {
    Uuid::now_v7().to_string()
}

async fn role(store: &dyn ScoringStore) -> Uuid {
    store
        .create_role(&crate::v3::live_mariadb::unique("Role"))
        .await
        .unwrap_or_else(|error| panic!("the role is created: {error}"))
        .id
}

async fn rows_of(store: &dyn ScoringStore, person: &str) -> Vec<PersonRole> {
    store
        .assignments()
        .await
        .unwrap_or_else(|error| panic!("the rows load: {error}"))
        .into_iter()
        .filter(|row| row.person_id == person)
        .collect()
}

async fn open_main_id(store: &dyn ScoringStore, person: &str) -> Uuid {
    rows_of(store, person)
        .await
        .iter()
        .find(|row| row.kind == RoleKind::Main && row.valid_to.is_none())
        .map_or_else(|| panic!("{person} has an open main row"), |row| row.id)
}

async fn hold_row(db: &DatabaseConnection, table: &str, id: Uuid) -> sea_orm::DatabaseTransaction {
    let held = db
        .begin()
        .await
        .unwrap_or_else(|error| panic!("the second transaction begins: {error}"));
    held.execute_raw(bound(
        TenantId::TEST,
        Statement::from_sql_and_values(
            DbBackend::MySql,
            format!(
                "SELECT id FROM {table} WHERE insight_tenant_id = {{tenant}} AND id = ? FOR UPDATE"
            ),
            [id.to_string().into()],
        ),
    ))
    .await
    .unwrap_or_else(|error| panic!("the row is locked: {error}"));

    held
}

#[tokio::test]
async fn a_main_role_change_does_not_wait_for_a_lock_on_another_persons_row() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let store = MariaScoring::new(db.clone(), 90, TenantId::TEST);
    let first = role(&store).await;
    let second = role(&store).await;
    let changed = person();
    let other = person();
    for who in [&changed, &other] {
        store
            .set_main(who, Some(first), day(1, 5))
            .await
            .unwrap_or_else(|error| panic!("the main role is saved: {error}"));
    }
    let held = hold_row(
        &db,
        "scoring_person_role",
        open_main_id(&store, &other).await,
    )
    .await;

    let saved = tokio::time::timeout(
        UNBLOCKED_WITHIN,
        store.set_main(&changed, Some(second), day(2, 1)),
    )
    .await;

    let _ = held.rollback().await;
    assert!(matches!(saved, Ok(Ok(()))), "{saved:?}");
    let open: Vec<Option<Uuid>> = rows_of(&store, &changed)
        .await
        .iter()
        .filter(|row| row.valid_to.is_none())
        .map(|row| row.role_id)
        .collect();
    assert_eq!(open, [Some(second)]);
}

#[tokio::test]
async fn a_run_does_not_wait_for_a_lock_on_a_row_it_does_not_change() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let store = MariaScoring::new(db.clone(), 90, TenantId::TEST);
    let chosen = role(&store).await;
    let pinned = person();
    let newcomer = person();
    store
        .set_main(&pinned, Some(chosen), day(1, 5))
        .await
        .unwrap_or_else(|error| panic!("the main role is saved: {error}"));
    let held = hold_row(
        &db,
        "scoring_person_role",
        open_main_id(&store, &pinned).await,
    )
    .await;
    let resolved = [ResolvedMain {
        person_id: newcomer.clone(),
        role_id: None,
        source: None,
    }];
    let document = EncodedRun::encode(&json!({"n": 1})).unwrap_or_else(|error| panic!("{error}"));
    let id = crate::v3::live_mariadb::unique("run");
    let run = NewRun {
        id: &id,
        document: &document,
        by: "admin",
    };

    let published = tokio::time::timeout(
        UNBLOCKED_WITHIN,
        store.publish_run(&resolved, day(2, 1), run),
    )
    .await;

    let _ = held.rollback().await;
    assert!(matches!(published, Ok(Ok(()))), "{published:?}");
}

#[tokio::test]
async fn a_main_role_change_waits_for_a_role_delete_that_runs_and_then_finds_no_role() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let store = MariaScoring::new(db.clone(), 90, TenantId::TEST);
    let gone = role(&store).await;
    let holder = person();
    let rule = store
        .rule()
        .await
        .unwrap_or_else(|error| panic!("the rule loads: {error}"));
    let deleting = hold_row(&db, "scoring_main_role_rule", rule.id).await;
    deleting
        .execute_raw(bound(
            TenantId::TEST,
            Statement::from_sql_and_values(
                DbBackend::MySql,
                "DELETE FROM scoring_role WHERE insight_tenant_id = {tenant} AND id = ?",
                [gone.to_string().into()],
            ),
        ))
        .await
        .unwrap_or_else(|error| panic!("the role is deleted: {error}"));
    let writer = store.clone();
    let person_id = holder.clone();
    let mut change =
        tokio::spawn(async move { writer.set_main(&person_id, Some(gone), day(2, 1)).await });

    let early = tokio::time::timeout(STILL_WAITING_AFTER, &mut change).await;
    assert!(early.is_err(), "the change did not wait: {early:?}");
    deleting
        .commit()
        .await
        .unwrap_or_else(|error| panic!("the delete commits: {error}"));
    let late = tokio::time::timeout(UNBLOCKED_WITHIN, change).await;

    assert!(matches!(late, Ok(Ok(Err(StoreError::Missing)))), "{late:?}");
    assert_eq!(rows_of(&store, &holder).await, Vec::new());
}

#[tokio::test]
async fn a_run_stores_one_main_row_for_each_of_many_new_people() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;
    let store = MariaScoring::new(db, 90, TenantId::TEST);
    let given = role(&store).await;
    let mut rule = store
        .rule()
        .await
        .unwrap_or_else(|error| panic!("the rule loads: {error}"));
    rule.default_role_id = Some(given);
    store
        .save_rule(&rule)
        .await
        .unwrap_or_else(|error| panic!("the rule is saved: {error}"));
    let resolved: Vec<ResolvedMain> = (0..1201)
        .map(|_| ResolvedMain {
            person_id: person(),
            role_id: Some(given),
            source: Some(crate::v3::domain::scoring::roles::RoleSource::Default),
        })
        .collect();
    let document = EncodedRun::encode(&json!({"n": 1})).unwrap_or_else(|error| panic!("{error}"));
    let id = crate::v3::live_mariadb::unique("run");
    let run = NewRun {
        id: &id,
        document: &document,
        by: "admin",
    };

    let published = store.publish_run(&resolved, day(2, 1), run).await;

    assert!(published.is_ok(), "{published:?}");
    let stored = store
        .assignments()
        .await
        .unwrap_or_else(|error| panic!("the rows load: {error}"));
    let open = stored
        .iter()
        .filter(|row| row.role_id == Some(given) && row.valid_to.is_none())
        .count();
    assert_eq!(open, resolved.len());
}

fn named<T: PartialEq + Copy>(known: &[(T, &'static str)], id: T) -> &'static str {
    known
        .iter()
        .find(|(known_id, _)| *known_id == id)
        .map_or("?", |(_, name)| *name)
}

fn line(
    row: &PersonRole,
    people: &[(&str, &'static str)],
    roles: &[(Uuid, &'static str)],
) -> String {
    let role = row.role_id.map_or("none", |id| named(roles, id));
    let date = |date: Option<NaiveDate>| date.map_or_else(|| "-".to_owned(), |day| day.to_string());

    format!(
        "{} {:?} {role} {:?} {}..{}",
        named(people, row.person_id.as_str()),
        row.kind,
        row.source,
        date(row.valid_from),
        date(row.valid_to)
    )
}

async fn each_person_change_reads_and_writes_only_that_persons_rows(store: &dyn ScoringStore) {
    let first = role(store).await;
    let second = role(store).await;
    let ada = person();
    let bea = person();
    let document = EncodedRun::encode(&json!({"n": 1})).unwrap_or_else(|error| panic!("{error}"));
    let run = crate::v3::live_mariadb::unique("run");
    store
        .insert_run(&run, &document, "admin")
        .await
        .unwrap_or_else(|error| panic!("the run is stored: {error}"));

    let steps: [Result<(), StoreError>; 8] = [
        store.set_main(&bea, Some(first), day(1, 5)).await,
        store.add_additional(&bea, second, day(1, 5)).await,
        store.set_main(&ada, Some(first), day(1, 5)).await,
        store.set_main(&ada, Some(second), day(2, 1)).await,
        store.add_additional(&ada, first, day(2, 1)).await,
        store.add_additional(&ada, first, day(3, 1)).await,
        store.remove_additional(&ada, first, day(3, 1)).await,
        store.set_main(&ada, None, day(3, 1)).await,
    ];
    let cleared = [store.clear_main(&ada).await, store.clear_main(&bea).await];
    let absent = store.remove_additional(&ada, first, day(4, 1)).await;

    assert!(steps.iter().all(Result::is_ok), "{steps:?}");
    assert!(
        matches!(cleared, [Ok(true), Ok(true)]),
        "both people held an administrator row: {cleared:?}"
    );
    assert!(matches!(absent, Err(StoreError::Missing)), "{absent:?}");
    let people = [(ada.as_str(), "ada"), (bea.as_str(), "bea")];
    let roles = [(first, "first"), (second, "second")];
    let mut lines = Vec::new();
    for (who, _) in people {
        for row in rows_of(store, who).await {
            lines.push(line(&row, &people, &roles));
        }
    }
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "ada Additional first Admin 2026-02-01..2026-03-01",
            "ada Main first Admin 2026-01-05..2026-02-01",
            "ada Main none Rule 2026-03-01..-",
            "ada Main second Admin 2026-02-01..2026-03-01",
            "bea Additional second Admin 2026-01-05..-",
            "bea Main first Rule 2026-01-05..-",
        ]
    );
}

#[tokio::test]
async fn each_person_change_reads_and_writes_only_that_persons_rows_in_memory() {
    each_person_change_reads_and_writes_only_that_persons_rows(&MemoryScoring::default()).await;
}

#[tokio::test]
async fn each_person_change_reads_and_writes_only_that_persons_rows_in_mariadb() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;

    each_person_change_reads_and_writes_only_that_persons_rows(&MariaScoring::new(
        db,
        90,
        TenantId::TEST,
    ))
    .await;
}

fn catalog_with_two_people() -> (crate::v3::store::scoring_catalog::Catalog, Uuid) {
    let mut catalog = crate::v3::store::scoring_catalog::Catalog::default();
    let lead = catalog
        .create_role("Lead")
        .unwrap_or_else(|error| panic!("the role is created: {error}"))
        .id;
    for who in ["ada", "bea"] {
        catalog
            .set_main(who, Some(lead), day(1, 5), true)
            .unwrap_or_else(|error| panic!("the main role is saved: {error}"));
    }

    (catalog, lead)
}

#[test]
fn a_second_main_role_changes_the_open_row_and_adds_one_row() {
    let (before, _) = catalog_with_two_people();
    let mut after = before.clone();
    let saved = after.set_main("ada", None, day(2, 1), true);
    assert!(saved.is_ok(), "{saved:?}");

    let changes = catalog_changes(&before, &after);

    let closed: Vec<(&str, Option<NaiveDate>)> = changes
        .assignments
        .changed
        .iter()
        .map(|row| (row.person_id.as_str(), row.valid_to))
        .collect();
    let opened: Vec<(&str, Option<Uuid>)> = changes
        .assignments
        .added
        .iter()
        .map(|row| (row.person_id.as_str(), row.role_id))
        .collect();
    assert_eq!(closed, [("ada", Some(day(2, 1)))]);
    assert_eq!(opened, [("ada", None)]);
    assert!(changes.assignments.removed.is_empty());
    assert!(changes.roles.removed.is_empty());
    assert!(changes.roles.changed.is_empty());
    assert!(changes.roles.added.is_empty());
    assert!(changes.rule.is_none());
}

#[test]
fn a_deleted_role_is_removed_and_its_rows_and_the_rule_change() {
    let (mut before, lead) = catalog_with_two_people();
    before.rule.default_role_id = Some(lead);
    let mut after = before.clone();
    let deleted = after.delete_role(lead, day(2, 1));
    assert!(deleted.is_ok(), "{deleted:?}");

    let changes = catalog_changes(&before, &after);

    assert_eq!(changes.roles.removed, [lead]);
    assert_eq!(changes.assignments.changed.len(), 2);
    assert_eq!(changes.assignments.added.len(), 2);
    assert_eq!(
        changes
            .rule
            .map(|change| (change.stored_id, change.rule.default_role_id)),
        Some((before.rule.id, None))
    );
}

#[test]
fn a_catalog_that_did_not_change_has_nothing_to_write() {
    let (catalog, _) = catalog_with_two_people();

    let changes = catalog_changes(&catalog, &catalog);

    assert!(changes.roles.changed.is_empty() && changes.roles.added.is_empty());
    assert!(changes.assignments.changed.is_empty() && changes.assignments.added.is_empty());
    assert!(changes.assignments.removed.is_empty() && changes.roles.removed.is_empty());
    assert!(changes.rule.is_none());
}
