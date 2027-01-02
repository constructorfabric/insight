use std::time::Duration;

use sea_orm::{
    ConnectionTrait as _, DatabaseConnection, DatabaseTransaction, DbBackend, FromQueryResult,
    Statement, TransactionTrait as _, Value,
};
use serde_json::json;
use uuid::Uuid;

use crate::v3::domain::access::{Caller, Entry, Grantee, Level, PersonId, TenantId};
use crate::v3::domain::definition::{
    Change, DefinitionId, DefinitionKind, DefinitionLabel, Definitions,
};
use crate::v3::domain::folders::{DefinitionStore, FolderError, FolderId, FolderName, Folders};
use crate::v3::domain::sharing::{Granting, Shared};
use crate::v3::live_mariadb::{database_or_skip, store_or_skip, unique};
use crate::v3::store::bound;

const HELD_FOR: Duration = Duration::from_millis(300);

const LOCK_DASHBOARD: &str =
    "SELECT id FROM dashboards WHERE insight_tenant_id = {tenant} AND id = ? FOR UPDATE";
const DROP_DASHBOARD_GRANT: &str = "DELETE FROM dashboard_grants
WHERE insight_tenant_id = {tenant} AND dashboard = ? AND grantee = ?";
const LOCK_FOLDER: &str =
    "SELECT id FROM folders WHERE insight_tenant_id = {tenant} AND id = ? FOR UPDATE";
const DROP_FOLDER_GRANT: &str = "DELETE FROM folder_grants
WHERE insight_tenant_id = {tenant} AND folder_id = ? AND grantee = ?";

#[derive(Debug, FromQueryResult)]
struct TotalRow {
    total: i64,
}

fn a_person() -> PersonId {
    PersonId::new(Uuid::now_v7())
}

fn board(prefix: &str) -> DefinitionId {
    DefinitionId::parse(&unique(prefix)).unwrap_or_else(|error| panic!("{error}"))
}

fn created(id: &DefinitionId, owner: PersonId) -> [Change; 2] {
    [
        Change::Create(
            DefinitionKind::Dashboard,
            id.clone(),
            DefinitionLabel::of_id(id),
            json!({ "title": "Board", "items": [] }),
        ),
        Change::Own {
            dashboard: id.clone(),
            owner,
        },
    ]
}

async fn folder_of(store: &dyn DefinitionStore, owner: PersonId) -> FolderId {
    store
        .create_folder(
            owner,
            FolderName::parse("Raced").unwrap_or_else(|error| panic!("{error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .id
}

async fn granted(store: &dyn DefinitionStore, shared: Shared<'_>, grantee: PersonId, by: PersonId) {
    let granting = store
        .grant(shared, Grantee::Person(grantee), Level::Editor, by)
        .await
        .unwrap_or_else(|error| panic!("{error:?}"));

    assert_eq!(granting, Granting::Done, "the owner grants it");
}

/// A withdrawal that holds the row of what it shares and has deleted the
/// grant, but has not committed yet.
async fn withdrawal_in_flight(
    db: &DatabaseConnection,
    lock: &str,
    drop: &str,
    shared: Value,
    grantee: PersonId,
) -> DatabaseTransaction {
    let transaction = db.begin().await.unwrap_or_else(|error| panic!("{error}"));
    for (sql, values) in [
        (lock, vec![shared.clone()]),
        (drop, vec![shared, grantee.to_string().into()]),
    ] {
        transaction
            .execute_raw(bound(
                TenantId::TEST,
                Statement::from_sql_and_values(DbBackend::MySql, sql, values),
            ))
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }

    transaction
}

async fn committed_later(transaction: DatabaseTransaction) {
    tokio::time::sleep(HELD_FOR).await;
    transaction
        .commit()
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

async fn carries(db: &DatabaseConnection, folder: FolderId, board: &DefinitionId) -> i64 {
    TotalRow::find_by_statement(Statement::from_sql_and_values(
        DbBackend::MySql,
        "SELECT COUNT(*) AS total FROM folder_entries WHERE folder_id = ? AND dashboard = ? AND carries",
        [folder.to_string().into(), board.as_str().into()],
    ))
    .one(db)
    .await
    .unwrap_or_else(|error| panic!("{error}"))
    .map_or(-1, |row| row.total)
}

async fn removed(store: &dyn DefinitionStore, boards: &[&DefinitionId], folders: &[FolderId]) {
    for id in boards {
        Definitions::delete(store, DefinitionKind::Dashboard, id)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }
    for id in folders {
        store
            .delete_folder(*id)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

#[tokio::test]
async fn an_entry_placed_during_a_withdrawal_of_its_dashboard_does_not_carry() {
    let Some(store) = store_or_skip().await else {
        return;
    };
    let Some(db) = database_or_skip().await else {
        return;
    };
    let (owner, editor) = (a_person(), a_person());
    let shared = board("withdrawn");
    store
        .apply(&created(&shared, owner))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    granted(&store, Shared::Dashboard(&shared), editor, owner).await;
    let theirs = folder_of(&store, editor).await;

    let withdrawal = withdrawal_in_flight(
        &db,
        LOCK_DASHBOARD,
        DROP_DASHBOARD_GRANT,
        shared.as_str().into(),
        editor,
    )
    .await;
    let (placed, ()) = tokio::join!(
        store.add_entry(theirs, &shared, Caller::admin(editor), Entry::Carrying),
        committed_later(withdrawal)
    );
    let carrying = carries(&db, theirs, &shared).await;

    removed(&store, &[&shared], &[theirs]).await;
    assert!(
        matches!(
            placed,
            Ok(Entry::Filing) | Err(FolderError::DashboardNotFound(_))
        ),
        "{placed:?}"
    );
    assert_eq!(carrying, 0);
}

#[tokio::test]
async fn a_copy_made_during_a_withdrawal_of_a_folder_grant_does_not_carry_into_that_folder() {
    let Some(store) = store_or_skip().await else {
        return;
    };
    let Some(db) = database_or_skip().await else {
        return;
    };
    let (holder, placer) = (a_person(), a_person());
    let held = folder_of(&store, holder).await;
    granted(&store, Shared::Folder(held), placer, holder).await;
    let (source, copy) = (board("source"), board("copy"));
    store
        .apply(&created(&source, placer))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    store
        .add_entry(held, &source, Caller::admin(placer), Entry::Carrying)
        .await
        .unwrap_or_else(|error| panic!("{error}"));

    let withdrawal = withdrawal_in_flight(
        &db,
        LOCK_FOLDER,
        DROP_FOLDER_GRANT,
        held.to_string().into(),
        placer,
    )
    .await;
    let [create, own] = created(&copy, placer);
    let carry = Change::CarryEntries {
        from: source.clone(),
        to: copy.clone(),
        placer: Caller::admin(placer),
    };
    let changes = [create, own, carry];
    let (copied, ()) = tokio::join!(store.apply(&changes), committed_later(withdrawal));
    let carrying = carries(&db, held, &copy).await;

    removed(&store, &[&source, &copy], &[held]).await;
    assert!(copied.is_ok(), "{copied:?}");
    assert_eq!(carrying, 0);
}
