use chrono::NaiveDate;
use uuid::Uuid;

use super::{MariaScoring, MemoryScoring, ScoringStore};
use crate::v3::domain::access::TenantId;
use crate::v3::domain::scoring::roles::{PersonRole, RoleKind};

fn day(month: u32, day_of_month: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, month, day_of_month)
        .unwrap_or_else(|| panic!("date 2026-{month}-{day_of_month}"))
}

async fn role(store: &dyn ScoringStore) -> Uuid {
    store
        .create_role(&crate::v3::live_mariadb::unique("Role"))
        .await
        .unwrap_or_else(|error| panic!("the role is created: {error}"))
        .id
}

type Shown = (String, Option<Uuid>, RoleKind, bool);

fn shown(rows: &[PersonRole], people: &[&str]) -> Vec<Shown> {
    let mut kept: Vec<Shown> = rows
        .iter()
        .filter(|row| people.contains(&row.person_id.as_str()))
        .map(|row| {
            (
                row.person_id.clone(),
                row.role_id,
                row.kind,
                row.valid_to.is_none(),
            )
        })
        .collect();
    kept.sort_by_key(order);
    kept
}

fn order(row: &Shown) -> (String, Option<Uuid>, bool, bool) {
    let (person, role, kind, open) = row;

    (person.clone(), *role, *kind == RoleKind::Additional, *open)
}

struct History {
    ada: String,
    bea: String,
    first: Uuid,
    second: Uuid,
    third: Uuid,
}

async fn two_people_with_closed_rows(store: &dyn ScoringStore) -> History {
    let history = History {
        ada: Uuid::now_v7().to_string(),
        bea: Uuid::now_v7().to_string(),
        first: role(store).await,
        second: role(store).await,
        third: role(store).await,
    };
    let saved = async {
        store
            .set_main(&history.ada, Some(history.first), day(1, 5))
            .await?;
        store
            .set_main(&history.ada, Some(history.second), day(2, 1))
            .await?;
        store
            .add_additional(&history.ada, history.third, day(2, 2))
            .await?;
        store
            .remove_additional(&history.ada, history.third, day(2, 3))
            .await?;
        store
            .add_additional(&history.ada, history.first, day(2, 4))
            .await?;
        store
            .set_main(&history.bea, Some(history.first), day(1, 5))
            .await?;
        store
            .set_main(&history.bea, Some(history.third), day(3, 1))
            .await
    };
    saved
        .await
        .unwrap_or_else(|error| panic!("the history is saved: {error}"));

    history
}

async fn each_read_returns_only_the_rows_it_names(store: &dyn ScoringStore) {
    let History {
        ada,
        bea,
        first,
        second,
        third,
    } = two_people_with_closed_rows(store).await;
    let both = [ada.as_str(), bea.as_str()];
    let sorted = |mut rows: Vec<Shown>| {
        rows.sort_by_key(order);
        rows
    };
    let ada_open = vec![
        (ada.clone(), Some(first), RoleKind::Additional, true),
        (ada.clone(), Some(second), RoleKind::Main, true),
    ];
    let ada_closed = vec![
        (ada.clone(), Some(first), RoleKind::Main, false),
        (ada.clone(), Some(third), RoleKind::Additional, false),
    ];
    let bea_open = vec![(bea.clone(), Some(third), RoleKind::Main, true)];

    let open = store
        .open_assignments()
        .await
        .unwrap_or_else(|error| panic!("the open rows load: {error}"));
    let open_of_ada = store
        .open_assignments_of(&ada)
        .await
        .unwrap_or_else(|error| panic!("the open rows of one person load: {error}"));
    let all_of_ada = store
        .person_assignments(&ada)
        .await
        .unwrap_or_else(|error| panic!("the rows of one person load: {error}"));

    assert!(
        open.iter().all(|row| row.valid_to.is_none()),
        "should hold no closed row: {open:?}"
    );
    assert_eq!(
        shown(&open, &both),
        sorted([ada_open.clone(), bea_open].concat()),
        "the open rows"
    );
    assert_eq!(open_of_ada.len(), 2, "{open_of_ada:?}");
    assert_eq!(
        shown(&open_of_ada, &both),
        sorted(ada_open.clone()),
        "the open rows of one person"
    );
    assert_eq!(all_of_ada.len(), 4, "{all_of_ada:?}");
    assert_eq!(
        shown(&all_of_ada, &both),
        sorted([ada_open, ada_closed].concat()),
        "each row of one person"
    );
}

#[tokio::test]
async fn each_read_returns_only_the_rows_it_names_in_memory() {
    each_read_returns_only_the_rows_it_names(&MemoryScoring::default()).await;
}

#[tokio::test]
async fn each_read_returns_only_the_rows_it_names_in_mariadb() {
    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };
    let _turn = crate::v3::live_mariadb::TURN.lock().await;

    each_read_returns_only_the_rows_it_names(&MariaScoring::new(db, 90, TenantId::TEST)).await;
}

#[tokio::test]
async fn the_open_rows_have_an_index_that_starts_with_the_tenant_and_the_close_date() {
    use sea_orm::{ConnectionTrait, DbBackend, Statement};

    let Some(db) = crate::v3::live_mariadb::database_or_skip().await else {
        return;
    };

    let first_columns = db
        .query_all_raw(Statement::from_string(
            DbBackend::MySql,
            "SELECT GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX) AS first_column
             FROM information_schema.STATISTICS
             WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'scoring_person_role'
               AND SEQ_IN_INDEX <= 2
             GROUP BY INDEX_NAME"
                .to_owned(),
        ))
        .await
        .unwrap_or_else(|error| panic!("the indexes are listed: {error}"))
        .iter()
        .map(|row| row.try_get::<String>("", "first_column"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|error| panic!("an index names its first column: {error}"));

    assert!(
        first_columns
            .iter()
            .any(|columns| columns == "insight_tenant_id,valid_to"),
        "{first_columns:?}"
    );
}

#[test]
fn before_the_first_run_a_person_with_a_main_row_has_an_open_main_row() {
    let mut catalog = crate::v3::store::scoring_catalog::Catalog::default();
    let mut roles = Vec::new();
    for name in ["Lead", "Analyst"] {
        let created = catalog
            .create_role(name)
            .unwrap_or_else(|error| panic!("the role is created: {error}"));
        roles.push(created.id);
    }
    let run_published = false;
    let changed = (|| {
        catalog.set_main("ada", Some(roles[0]), day(1, 5), run_published)?;
        catalog.set_main("ada", Some(roles[1]), day(1, 6), run_published)?;
        catalog.set_main("ada", None, day(1, 7), run_published)?;
        catalog.set_main("bea", Some(roles[0]), day(1, 5), run_published)?;
        catalog.add_additional("bea", roles[1], day(1, 6))?;
        catalog.remove_additional("bea", roles[1], day(1, 7))?;
        catalog.clear_main("bea")?;
        catalog.set_main("cy", Some(roles[0]), day(1, 5), run_published)?;
        catalog.set_main("cy", Some(roles[1]), day(1, 6), run_published)?;
        catalog.delete_role(roles[0], day(1, 8))?;
        catalog.delete_role(roles[1], day(1, 9))
    })();
    assert!(changed.is_ok(), "{changed:?}");

    let mains = |open_only: bool| -> std::collections::BTreeSet<&str> {
        catalog
            .assignments
            .iter()
            .filter(|row| row.kind == RoleKind::Main && (!open_only || row.valid_to.is_none()))
            .map(|row| row.person_id.as_str())
            .collect()
    };
    assert_eq!(mains(true), mains(false));
    assert_eq!(mains(false).len(), 3, "{:?}", catalog.assignments);
}
