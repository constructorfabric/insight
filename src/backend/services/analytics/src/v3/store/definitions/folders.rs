use std::collections::BTreeMap;

use async_trait::async_trait;
use sea_orm::{
    ConnectionTrait as _, DatabaseTransaction, DbBackend, DbErr, FromQueryResult, Statement, Value,
};

use super::dashboards::{level_of, owner_of};
use super::visibility::{Clause, dashboard_unfiled, dashboard_visible, folder_visible};
use super::{MariaDefinitions, TotalRow};
use crate::v3::domain::access::{Caller, Entry, FolderStanding, Level, Owner, PersonId, TenantId};
use crate::v3::domain::definition::{DefinitionId, DefinitionStoreError};
use crate::v3::domain::folders::{
    Folder, FolderError, FolderId, FolderList, FolderName, FolderSummary, Folders, HeldFolder,
    MAX_FOLDERS, SeenFolder,
};
use crate::v3::store::{bound, seed_lock_row};

const LIST_FOLDERS: &str = "SELECT folders.id, folders.name, folders.owner_person_id,
(SELECT COUNT(*) FROM folder_entries counted
JOIN dashboards ON dashboards.insight_tenant_id = {tenant} AND dashboards.id = counted.dashboard
WHERE counted.insight_tenant_id = {tenant} AND counted.folder_id = folders.id
AND {visible}) AS dashboards
FROM folders
WHERE folders.insight_tenant_id = {tenant} AND {folder_visible}
ORDER BY folders.name, folders.id";

const GRANTS_TO_CALLER: &str = "SELECT folder_id, level FROM folder_grants
WHERE insight_tenant_id = {tenant} AND grantee IN (?, 'everyone')";

const COUNT_UNFILED: &str = "SELECT COUNT(*) AS total FROM dashboards
WHERE dashboards.insight_tenant_id = {tenant} AND {visible} AND {unfiled}";

pub(super) const LOCK_TABLE: &str = "folders_lock";

const LOCK_FOLDERS: &str =
    "SELECT id FROM folders_lock WHERE insight_tenant_id = {tenant} AND id = 1 FOR UPDATE";

const COUNT_FOLDERS: &str = "SELECT COUNT(*) AS total FROM folders
WHERE insight_tenant_id = {tenant} AND owner_person_id = ?";

const INSERT_FOLDER: &str = "INSERT INTO folders
(insight_tenant_id, id, name, owner_person_id, created_at, updated_at)
VALUES ({tenant}, ?, ?, ?, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))";

const FOLDER: &str = "SELECT id, name, owner_person_id FROM folders
WHERE insight_tenant_id = {tenant} AND id = ?";

const FOLDER_GRANTS_REACHING: &str = "SELECT folder_id, level FROM folder_grants
WHERE insight_tenant_id = {tenant} AND folder_id = ? AND grantee IN (?, 'everyone')";

const RENAME_FOLDER: &str = "UPDATE folders SET name = ?, updated_at = UTC_TIMESTAMP(6)
WHERE insight_tenant_id = {tenant} AND id = ?";

const DELETE_FOLDER: &str = "DELETE FROM folders WHERE insight_tenant_id = {tenant} AND id = ?";

const FOLDERS_HOLDING: &str = "SELECT holding.id, holding.name, holding.owner_person_id
FROM folder_entries held
JOIN folders holding ON holding.insight_tenant_id = {tenant} AND holding.id = held.folder_id
WHERE held.insight_tenant_id = {tenant} AND held.dashboard = ? AND {folder_visible}
ORDER BY holding.name, holding.id";

pub(super) const COUNT_DASHBOARD: &str =
    "SELECT COUNT(*) AS total FROM dashboards WHERE insight_tenant_id = {tenant} AND id = ?";

/// INVARIANT: [`ADD_ENTRY`] runs after this lock. At READ COMMITTED its
/// read takes no lock, and a grant change holds this row while it runs.
const LOCK_DASHBOARD: &str =
    "SELECT id FROM dashboards WHERE insight_tenant_id = {tenant} AND id = ? FOR UPDATE";

/// INVARIANT: the driver reports found rows, so adding an entry already
/// there still counts one and only an unseen dashboard counts none.
const ADD_ENTRY: &str = "INSERT INTO folder_entries
(insight_tenant_id, folder_id, dashboard, placed_by, carries, created_at)
SELECT {tenant}, ?, dashboards.id, ?, ? AND (dashboards.owner_person_id IS NULL
OR dashboards.owner_person_id = ?
OR EXISTS (SELECT 1 FROM dashboard_grants qualifying
WHERE qualifying.insight_tenant_id = {tenant} AND qualifying.dashboard = dashboards.id
AND qualifying.level = 'editor' AND qualifying.grantee IN (?, 'everyone'))), UTC_TIMESTAMP(6)
FROM dashboards
WHERE dashboards.insight_tenant_id = {tenant} AND dashboards.id = ? AND {visible}
ON DUPLICATE KEY UPDATE
placed_by = IF(VALUES(carries), VALUES(placed_by), folder_entries.placed_by),
carries = folder_entries.carries OR VALUES(carries)";

const ENTRY_CARRIES: &str = "SELECT COUNT(*) AS total FROM folder_entries
WHERE insight_tenant_id = {tenant} AND folder_id = ? AND dashboard = ? AND carries";

const REMOVE_ENTRY: &str = "DELETE FROM folder_entries
WHERE insight_tenant_id = {tenant} AND folder_id = ? AND dashboard = ?
AND EXISTS (SELECT 1 FROM dashboards WHERE dashboards.insight_tenant_id = {tenant}
AND dashboards.id = ? AND {visible})";

#[derive(Debug, FromQueryResult)]
struct FolderRow {
    id: String,
    name: String,
    owner_person_id: Option<String>,
}

#[derive(Debug, FromQueryResult)]
struct SummaryRow {
    id: String,
    name: String,
    owner_person_id: Option<String>,
    dashboards: i64,
}

#[derive(Debug, FromQueryResult)]
struct FolderGrantRow {
    folder_id: String,
    level: String,
}

fn folder(id: &str, name: &str, owner: Option<&str>) -> Result<Folder, DefinitionStoreError> {
    let unreadable = || DefinitionStoreError::UnreadableRow("folder");

    Ok(Folder {
        id: FolderId::parse(id).map_err(|_| unreadable())?,
        name: FolderName::parse(name).map_err(|_| unreadable())?,
        owner: owner_of(owner)?,
    })
}

pub(super) fn statement(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::MySql, sql, values)
}

pub(super) fn list_statement(caller: Caller) -> Statement {
    let (visible, mut values) = dashboard_visible(caller);
    let (folders, folder_values) = folder_visible("folders", caller);
    values.extend(folder_values);

    let sql = LIST_FOLDERS
        .replace("{visible}", &visible)
        .replace("{folder_visible}", &folders);

    statement(&sql, values)
}

pub(super) fn unfiled_statement(caller: Caller) -> Statement {
    let (visible, mut values) = dashboard_visible(caller);
    let (unfiled, unfiled_values) = dashboard_unfiled(caller);
    values.extend(unfiled_values);

    let sql = COUNT_UNFILED
        .replace("{visible}", &visible)
        .replace("{unfiled}", &unfiled);

    statement(&sql, values)
}

pub(super) fn holding_statement(dashboard: &DefinitionId, caller: Caller) -> Statement {
    let (visible, visible_values) = folder_visible("holding", caller);
    let mut values: Vec<Value> = vec![dashboard.as_str().into()];
    values.extend(visible_values);

    statement(
        &FOLDERS_HOLDING.replace("{folder_visible}", &visible),
        values,
    )
}

pub(super) fn add_entry_statement(
    folder: FolderId,
    dashboard: &DefinitionId,
    caller: Caller,
    entry: Entry,
) -> Statement {
    let (visible, visible_values): Clause = dashboard_visible(caller);
    let placer: Value = caller.person.to_string().into();
    let mut values: Vec<Value> = vec![
        folder.to_string().into(),
        placer.clone(),
        entry.carries().into(),
        placer.clone(),
        placer,
        dashboard.as_str().into(),
    ];
    values.extend(visible_values);

    statement(&ADD_ENTRY.replace("{visible}", &visible), values)
}

pub(super) async fn lock_folders(
    transaction: &DatabaseTransaction,
    tenant: TenantId,
) -> Result<(), DbErr> {
    let locked = transaction
        .query_one_raw(bound(tenant, statement(LOCK_FOLDERS, vec![])))
        .await?;
    if locked.is_none() {
        return Err(DbErr::RecordNotFound("the folders lock row".to_owned()));
    }

    Ok(())
}

pub(super) fn remove_entry_statement(
    folder: FolderId,
    dashboard: &DefinitionId,
    caller: Caller,
) -> Statement {
    let (visible, visible_values) = dashboard_visible(caller);
    let mut values: Vec<Value> = vec![
        folder.to_string().into(),
        dashboard.as_str().into(),
        dashboard.as_str().into(),
    ];
    values.extend(visible_values);

    statement(&REMOVE_ENTRY.replace("{visible}", &visible), values)
}

pub(super) async fn folders_held(
    transaction: &DatabaseTransaction,
    tenant: TenantId,
    owner: PersonId,
) -> Result<usize, DbErr> {
    let held = TotalRow::find_by_statement(bound(
        tenant,
        statement(COUNT_FOLDERS, vec![owner.to_string().into()]),
    ))
    .one(transaction)
    .await?
    .map_or(0, |row| row.total);

    Ok(usize::try_from(held).unwrap_or(usize::MAX))
}

fn strongest(rows: Vec<FolderGrantRow>) -> Result<BTreeMap<String, Level>, DefinitionStoreError> {
    let mut levels: BTreeMap<String, Level> = BTreeMap::new();

    for row in rows {
        let level = level_of(&row.level)?;
        let held = levels.entry(row.folder_id).or_insert(level);
        *held = (*held).max(level);
    }

    Ok(levels)
}

#[async_trait]
impl Folders for MariaDefinitions {
    async fn list_folders(&self, caller: Caller) -> Result<FolderList, FolderError> {
        let rows = SummaryRow::find_by_statement(self.bound(list_statement(caller)))
            .all(&self.db)
            .await?;
        let grants = FolderGrantRow::find_by_statement(self.bound(statement(
            GRANTS_TO_CALLER,
            vec![caller.person.to_string().into()],
        )))
        .all(&self.db)
        .await?;
        let unfiled = TotalRow::find_by_statement(self.bound(unfiled_statement(caller)))
            .one(&self.db)
            .await?
            .map_or(0, |row| row.total);

        let levels = strongest(grants)?;
        let mut folders = Vec::with_capacity(rows.len());
        for row in rows {
            let held = HeldFolder {
                standing: FolderStanding {
                    owner: owner_of(row.owner_person_id.as_deref())?,
                    granted: levels.get(&row.id).copied(),
                },
                folder: folder(&row.id, &row.name, row.owner_person_id.as_deref())?,
            };
            let Some(seen) = SeenFolder::of(caller, held) else {
                continue;
            };
            folders.push(FolderSummary {
                seen,
                dashboards: u64::try_from(row.dashboards).unwrap_or(0),
            });
        }

        Ok(FolderList {
            folders,
            unfiled: u64::try_from(unfiled).unwrap_or(0),
        })
    }

    async fn create_folder(
        &self,
        owner: PersonId,
        name: FolderName,
    ) -> Result<Folder, FolderError> {
        seed_lock_row(&self.db, self.tenant, LOCK_TABLE).await?;
        let transaction = crate::v3::store::begin_read_committed(&self.db).await?;
        lock_folders(&transaction, self.tenant).await?;
        if folders_held(&transaction, self.tenant, owner).await? >= MAX_FOLDERS {
            return Err(FolderError::TooMany);
        }

        let id = FolderId::new();
        transaction
            .execute_raw(self.bound(statement(
                INSERT_FOLDER,
                vec![
                    id.to_string().into(),
                    name.as_str().into(),
                    owner.to_string().into(),
                ],
            )))
            .await?;
        transaction.commit().await?;

        Ok(Folder {
            id,
            name,
            owner: Owner::Person(owner),
        })
    }

    async fn held_folder(
        &self,
        id: FolderId,
        caller: Caller,
    ) -> Result<Option<HeldFolder>, DefinitionStoreError> {
        let row = FolderRow::find_by_statement(
            self.bound(statement(FOLDER, vec![id.to_string().into()])),
        )
        .one(&self.db)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let grants = FolderGrantRow::find_by_statement(self.bound(statement(
            FOLDER_GRANTS_REACHING,
            vec![id.to_string().into(), caller.person.to_string().into()],
        )))
        .all(&self.db)
        .await?;

        let held = folder(&row.id, &row.name, row.owner_person_id.as_deref())?;
        let granted = strongest(grants)?.into_values().max();

        Ok(Some(HeldFolder {
            standing: FolderStanding {
                owner: held.owner,
                granted,
            },
            folder: held,
        }))
    }

    async fn rename_folder(&self, id: FolderId, name: &FolderName) -> Result<bool, FolderError> {
        let result = self
            .db
            .execute_raw(self.bound(statement(
                RENAME_FOLDER,
                vec![name.as_str().into(), id.to_string().into()],
            )))
            .await?;

        Ok(result.rows_affected() > 0)
    }

    async fn delete_folder(&self, id: FolderId) -> Result<bool, FolderError> {
        let result = self
            .db
            .execute_raw(self.bound(statement(DELETE_FOLDER, vec![id.to_string().into()])))
            .await?;

        Ok(result.rows_affected() > 0)
    }

    async fn folders_holding(
        &self,
        dashboard: &DefinitionId,
        caller: Caller,
    ) -> Result<Vec<Folder>, FolderError> {
        let rows = FolderRow::find_by_statement(self.bound(holding_statement(dashboard, caller)))
            .all(&self.db)
            .await?;

        let mut folders = Vec::with_capacity(rows.len());
        for row in rows {
            folders.push(folder(&row.id, &row.name, row.owner_person_id.as_deref())?);
        }

        Ok(folders)
    }

    async fn add_entry(
        &self,
        folder: FolderId,
        dashboard: &DefinitionId,
        caller: Caller,
        entry: Entry,
    ) -> Result<Entry, FolderError> {
        let transaction = crate::v3::store::begin_read_committed(&self.db).await?;
        transaction
            .query_one_raw(self.bound(statement(LOCK_DASHBOARD, vec![dashboard.as_str().into()])))
            .await?;
        let added = transaction
            .execute_raw(self.bound(add_entry_statement(folder, dashboard, caller, entry)))
            .await
            .map_err(|error| match error.sql_err() {
                Some(sea_orm::SqlErr::ForeignKeyConstraintViolation(_)) => {
                    FolderError::FolderNotFound(folder)
                }
                _ => error.into(),
            })?;
        if added.rows_affected() == 0 {
            return Err(FolderError::DashboardNotFound(
                dashboard.as_str().to_owned(),
            ));
        }

        let carrying = TotalRow::find_by_statement(self.bound(statement(
            ENTRY_CARRIES,
            vec![folder.to_string().into(), dashboard.as_str().into()],
        )))
        .one(&transaction)
        .await?
        .map_or(0, |row| row.total);
        transaction.commit().await?;

        Ok(if carrying > 0 {
            Entry::Carrying
        } else {
            Entry::Filing
        })
    }

    async fn remove_entry(
        &self,
        folder: FolderId,
        dashboard: &DefinitionId,
        caller: Caller,
    ) -> Result<bool, FolderError> {
        let removed = self
            .db
            .execute_raw(self.bound(remove_entry_statement(folder, dashboard, caller)))
            .await?;

        Ok(removed.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests;
