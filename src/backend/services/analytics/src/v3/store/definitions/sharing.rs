use async_trait::async_trait;
use chrono::NaiveDateTime;
use sea_orm::{
    ConnectionTrait as _, DatabaseTransaction, DbErr, FromQueryResult, Statement, Value,
};

use super::dashboards::{level_of, owner_of};
use super::folders::{folders_held, lock_folders, statement};
use super::{MariaDefinitions, TotalRow, tags};
use crate::v3::domain::access::{Grantee, Level, Owner, PersonId, TenantId};
use crate::v3::domain::definition::{DefinitionId, DefinitionStoreError, Page};
use crate::v3::domain::folders::{FolderId, MAX_FOLDERS};
use crate::v3::domain::sharing::{
    Grant, Granting, Grants, Handover, Orphan, OrphanPage, Shared, Withdrawal,
};
use crate::v3::store::{bound, seed_lock_row};

const GRANTS_OF: &str = "SELECT grantee, level, granted_by, created_at FROM {table}
WHERE insight_tenant_id = {tenant} AND {key} = ?
ORDER BY created_at, grantee";

const GRANT: &str =
    "INSERT INTO {table} (insight_tenant_id, {key}, grantee, level, granted_by, created_at)
VALUES ({tenant}, ?, ?, ?, ?, UTC_TIMESTAMP(6))
ON DUPLICATE KEY UPDATE level = ?";

const WITHDRAW: &str =
    "DELETE FROM {table} WHERE insight_tenant_id = {tenant} AND {key} = ? AND grantee = ?";

const LOCK_SHARED: &str = "SELECT owner_person_id FROM {owned}
WHERE insight_tenant_id = {tenant} AND id = ? FOR UPDATE";

const LOCK_METRIC: &str = "SELECT NULL AS owner_person_id FROM metrics
WHERE insight_tenant_id = {tenant} AND id = ? FOR UPDATE";

/// INVARIANT: read right after [`LOCK_SHARED`], before any other read in the
/// transaction, so its snapshot starts once every other grant change of it
/// has committed; a locking read here would gap-lock other dashboards'
/// grants and deadlock their inserts.
const EDITOR_GRANTS: &str = "SELECT COUNT(*) AS total FROM {table}
WHERE insight_tenant_id = {tenant} AND {key} = ? AND level = 'editor'
AND grantee IN (?, 'everyone')";

const DEMOTE_ENTRIES: &str = "UPDATE folder_entries
JOIN dashboards placed ON placed.insight_tenant_id = {tenant}
AND placed.id = folder_entries.dashboard
SET folder_entries.carries = FALSE
WHERE folder_entries.insight_tenant_id = {tenant} AND folder_entries.dashboard = ?
AND folder_entries.carries
AND placed.owner_person_id IS NOT NULL
AND folder_entries.placed_by IS NOT NULL
AND placed.owner_person_id <> folder_entries.placed_by
AND NOT EXISTS (SELECT 1 FROM dashboard_grants editors
WHERE editors.insight_tenant_id = {tenant} AND editors.dashboard = folder_entries.dashboard
AND editors.level = 'editor' AND editors.grantee IN (folder_entries.placed_by, 'everyone'))";

const HAND_OVER: &str = "UPDATE {owned} SET owner_person_id = ?
WHERE insight_tenant_id = {tenant} AND id = ? AND owner_person_id = ?";

const PAGE_ORPHANED: &str = "SELECT id, name, owner_person_id, updated_at FROM {owned}
WHERE {orphaned}
ORDER BY name, id
LIMIT ? OFFSET ?";

const COUNT_ORPHANED: &str = "SELECT COUNT(*) AS total FROM {owned} WHERE {orphaned}";

const SHARED_FOLDER: &str = "EXISTS (SELECT 1 FROM folder_grants
WHERE folder_grants.insight_tenant_id = {tenant} AND folder_grants.folder_id = folders.id)";

#[derive(Debug, FromQueryResult)]
struct GrantRow {
    grantee: String,
    level: String,
    granted_by: String,
    created_at: NaiveDateTime,
}

#[derive(Debug, FromQueryResult)]
struct OwnerRow {
    owner_person_id: Option<String>,
}

#[derive(Debug, FromQueryResult)]
struct OrphanRow {
    id: String,
    name: String,
    owner_person_id: String,
    updated_at: NaiveDateTime,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Owned {
    Dashboards,
    Folders,
}

impl Owned {
    fn table(self) -> &'static str {
        match self {
            Self::Dashboards => "dashboards",
            Self::Folders => "folders",
        }
    }

    fn orphaned_only(self) -> Option<&'static str> {
        match self {
            Self::Dashboards => None,
            Self::Folders => Some(SHARED_FOLDER),
        }
    }
}

fn on(template: &str, shared: Shared<'_>) -> String {
    let (table, key) = match shared {
        Shared::Dashboard(_) => ("dashboard_grants", "dashboard"),
        Shared::Folder(_) => ("folder_grants", "folder_id"),
        Shared::Metric(_) => ("metric_grants", "metric"),
    };

    template.replace("{table}", table).replace("{key}", key)
}

fn key(shared: Shared<'_>) -> Value {
    match shared {
        Shared::Dashboard(id) | Shared::Metric(id) => id.as_str().into(),
        Shared::Folder(id) => id.to_string().into(),
    }
}

fn person(raw: &str) -> Result<PersonId, DefinitionStoreError> {
    PersonId::parse(raw).ok_or(DefinitionStoreError::UnreadableRow("person"))
}

#[derive(Debug)]
struct Standing {
    owner: Owner,
    sharer: bool,
}

fn lock_statement(shared: Shared<'_>) -> Statement {
    let sql = match shared {
        Shared::Dashboard(_) => LOCK_SHARED.replace("{owned}", Owned::Dashboards.table()),
        Shared::Folder(_) => LOCK_SHARED.replace("{owned}", Owned::Folders.table()),
        Shared::Metric(_) => LOCK_METRIC.to_owned(),
    };

    statement(&sql, vec![key(shared)])
}

fn editor_grants_statement(shared: Shared<'_>, by: PersonId) -> Statement {
    statement(
        &on(EDITOR_GRANTS, shared),
        vec![key(shared), by.to_string().into()],
    )
}

async fn locked_standing(
    transaction: &DatabaseTransaction,
    tenant: TenantId,
    shared: Shared<'_>,
    by: PersonId,
) -> Result<Option<Standing>, DefinitionStoreError> {
    let Some(row) = OwnerRow::find_by_statement(bound(tenant, lock_statement(shared)))
        .one(transaction)
        .await?
    else {
        return Ok(None);
    };
    let owner = owner_of(row.owner_person_id.as_deref())?;
    let editor = TotalRow::find_by_statement(bound(tenant, editor_grants_statement(shared, by)))
        .one(transaction)
        .await?
        .map_or(0, |row| row.total);

    Ok(Some(Standing {
        owner,
        sharer: matches!(shared, Shared::Metric(_)) || owner == Owner::Person(by) || editor > 0,
    }))
}

fn missing(shared: Shared<'_>) -> DefinitionStoreError {
    match shared {
        Shared::Dashboard(id) | Shared::Metric(id) => {
            DefinitionStoreError::Missing(id.as_str().to_owned())
        }
        Shared::Folder(id) => DefinitionStoreError::Missing(id.to_string()),
    }
}

pub(super) fn grant_statement(
    shared: Shared<'_>,
    grantee: Grantee,
    level: Level,
    granted_by: PersonId,
) -> Statement {
    statement(
        &on(GRANT, shared),
        vec![
            key(shared),
            grantee.to_string().into(),
            level.as_str().into(),
            granted_by.to_string().into(),
            level.as_str().into(),
        ],
    )
}

pub(super) fn demote_statement(dashboard: &DefinitionId) -> Statement {
    statement(DEMOTE_ENTRIES, vec![dashboard.as_str().into()])
}

pub(super) fn orphaned_clause(owned: Owned, administrators: &[PersonId]) -> (String, Vec<Value>) {
    let mut clauses = vec![
        "insight_tenant_id = {tenant}".to_owned(),
        "owner_person_id IS NOT NULL".to_owned(),
    ];
    let values: Vec<Value> = administrators
        .iter()
        .map(|person| person.to_string().into())
        .collect();
    if !administrators.is_empty() {
        let marks = vec!["?"; administrators.len()].join(", ");
        clauses.push(format!("owner_person_id NOT IN ({marks})"));
    }
    clauses.extend(owned.orphaned_only().map(str::to_owned));

    (clauses.join(" AND "), values)
}

pub(super) fn orphaned_page_statement(
    owned: Owned,
    administrators: &[PersonId],
    page: Page,
) -> Statement {
    let (clause, mut values) = orphaned_clause(owned, administrators);
    values.push(page.limit().into());
    values.push(page.offset().into());

    let sql = PAGE_ORPHANED
        .replace("{owned}", owned.table())
        .replace("{orphaned}", &clause);

    statement(&sql, values)
}

fn orphaned_count_statement(owned: Owned, administrators: &[PersonId]) -> Statement {
    let (clause, values) = orphaned_clause(owned, administrators);
    let sql = COUNT_ORPHANED
        .replace("{owned}", owned.table())
        .replace("{orphaned}", &clause);

    statement(&sql, values)
}

async fn demote(
    transaction: &DatabaseTransaction,
    tenant: TenantId,
    shared: Shared<'_>,
) -> Result<(), DbErr> {
    let Shared::Dashboard(dashboard) = shared else {
        return Ok(());
    };
    transaction
        .execute_raw(bound(tenant, demote_statement(dashboard)))
        .await?;

    Ok(())
}

async fn hand_over(
    transaction: &DatabaseTransaction,
    tenant: TenantId,
    owned: Owned,
    id: &str,
    from: PersonId,
    to: PersonId,
) -> Result<bool, DbErr> {
    let moved = transaction
        .execute_raw(bound(
            tenant,
            statement(
                &HAND_OVER.replace("{owned}", owned.table()),
                vec![to.to_string().into(), id.into(), from.to_string().into()],
            ),
        ))
        .await?;

    Ok(moved.rows_affected() > 0)
}

impl MariaDefinitions {
    async fn page_of(
        &self,
        owned: Owned,
        administrators: &[PersonId],
        page: Page,
    ) -> Result<OrphanPage, DefinitionStoreError> {
        let rows = OrphanRow::find_by_statement(self.bound(orphaned_page_statement(
            owned,
            administrators,
            page,
        )))
        .all(&self.db)
        .await?;
        let total = TotalRow::find_by_statement(
            self.bound(orphaned_count_statement(owned, administrators)),
        )
        .one(&self.db)
        .await?
        .map_or(0, |row| row.total);

        let items = rows
            .into_iter()
            .map(|row| {
                Ok(Orphan {
                    id: row.id,
                    name: row.name,
                    owner: person(&row.owner_person_id)?,
                    updated_at: row.updated_at.and_utc(),
                })
            })
            .collect::<Result<_, DefinitionStoreError>>()?;

        Ok(OrphanPage {
            items,
            total: u64::try_from(total).unwrap_or(0),
        })
    }
}

#[async_trait]
impl Grants for MariaDefinitions {
    async fn grants_of(&self, shared: Shared<'_>) -> Result<Vec<Grant>, DefinitionStoreError> {
        let rows = GrantRow::find_by_statement(
            self.bound(statement(&on(GRANTS_OF, shared), vec![key(shared)])),
        )
        .all(&self.db)
        .await?;

        rows.into_iter()
            .map(|row| {
                Ok(Grant {
                    grantee: Grantee::parse(&row.grantee)
                        .ok_or(DefinitionStoreError::UnreadableRow("grantee"))?,
                    level: level_of(&row.level)?,
                    granted_by: person(&row.granted_by)?,
                    created_at: row.created_at.and_utc(),
                })
            })
            .collect()
    }

    async fn grant(
        &self,
        shared: Shared<'_>,
        grantee: Grantee,
        level: Level,
        by: PersonId,
    ) -> Result<Granting, DefinitionStoreError> {
        let transaction = crate::v3::store::begin_read_committed(&self.db).await?;
        let standing = locked_standing(&transaction, self.tenant, shared, by)
            .await?
            .ok_or_else(|| missing(shared))?;
        if !standing.sharer {
            return Ok(Granting::NotSharer);
        }
        if let Grantee::Person(person) = grantee
            && standing.owner == Owner::Person(person)
        {
            return Ok(Granting::ToOwner);
        }

        transaction
            .execute_raw(self.bound(grant_statement(shared, grantee, level, by)))
            .await?;
        demote(&transaction, self.tenant, shared).await?;
        transaction.commit().await?;

        Ok(Granting::Done)
    }

    async fn withdraw(
        &self,
        shared: Shared<'_>,
        grantee: Grantee,
        by: PersonId,
    ) -> Result<Withdrawal, DefinitionStoreError> {
        let transaction = crate::v3::store::begin_read_committed(&self.db).await?;
        let standing = locked_standing(&transaction, self.tenant, shared, by)
            .await?
            .ok_or_else(|| missing(shared))?;
        if !standing.sharer {
            return Ok(Withdrawal::NotSharer);
        }

        transaction
            .execute_raw(self.bound(statement(
                &on(WITHDRAW, shared),
                vec![key(shared), grantee.to_string().into()],
            )))
            .await?;
        demote(&transaction, self.tenant, shared).await?;
        transaction.commit().await?;

        Ok(Withdrawal::Done)
    }

    async fn transfer(
        &self,
        dashboard: &DefinitionId,
        from: PersonId,
        to: PersonId,
    ) -> Result<Handover, DefinitionStoreError> {
        let shared = Shared::Dashboard(dashboard);
        seed_lock_row(&self.db, self.tenant, tags::LOCK_TABLE).await?;
        let transaction = crate::v3::store::begin_read_committed(&self.db).await?;
        tags::lock_tags(&transaction, self.tenant).await?;
        if !hand_over(
            &transaction,
            self.tenant,
            Owned::Dashboards,
            dashboard.as_str(),
            from,
            to,
        )
        .await?
        {
            return Ok(Handover::OwnerChanged);
        }

        transaction
            .execute_raw(self.bound(statement(
                &on(WITHDRAW, shared),
                vec![key(shared), to.to_string().into()],
            )))
            .await?;
        demote(&transaction, self.tenant, shared).await?;
        match tags::rescope_tags(&transaction, self.tenant, dashboard, Owner::Person(to)).await {
            Ok(()) => {}
            Err(DefinitionStoreError::TagsFull) => return Ok(Handover::RecipientFull),
            Err(error) => return Err(error),
        }
        transaction.commit().await?;

        Ok(Handover::Handed)
    }

    async fn transfer_folder(
        &self,
        folder: FolderId,
        from: PersonId,
        to: PersonId,
    ) -> Result<Handover, DefinitionStoreError> {
        let shared = Shared::Folder(folder);
        seed_lock_row(&self.db, self.tenant, super::folders::LOCK_TABLE).await?;
        let transaction = crate::v3::store::begin_read_committed(&self.db).await?;
        lock_folders(&transaction, self.tenant).await?;
        let id = folder.to_string();
        if !hand_over(&transaction, self.tenant, Owned::Folders, &id, from, to).await? {
            return Ok(Handover::OwnerChanged);
        }
        if folders_held(&transaction, self.tenant, to).await? > MAX_FOLDERS {
            return Ok(Handover::RecipientFull);
        }

        transaction
            .execute_raw(self.bound(statement(
                &on(WITHDRAW, shared),
                vec![key(shared), to.to_string().into()],
            )))
            .await?;
        transaction.commit().await?;

        Ok(Handover::Handed)
    }

    async fn page_orphaned(
        &self,
        administrators: &[PersonId],
        page: Page,
    ) -> Result<OrphanPage, DefinitionStoreError> {
        self.page_of(Owned::Dashboards, administrators, page).await
    }

    async fn page_orphaned_folders(
        &self,
        administrators: &[PersonId],
        page: Page,
    ) -> Result<OrphanPage, DefinitionStoreError> {
        self.page_of(Owned::Folders, administrators, page).await
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::v3::store::definitions::visibility::assert_bound;

    fn board() -> DefinitionId {
        DefinitionId::parse("delivery").unwrap_or_else(|error| panic!("{error}"))
    }

    #[test]
    fn every_sharing_write_binds_a_value_to_each_mark() {
        let person = PersonId::new(Uuid::from_u128(7));
        let id = board();
        let folder = FolderId::new();

        for shared in [
            Shared::Dashboard(&id),
            Shared::Folder(folder),
            Shared::Metric(&id),
        ] {
            assert_bound(&lock_statement(shared));
            assert_bound(&editor_grants_statement(shared, person));
            assert_bound(&grant_statement(
                shared,
                Grantee::Everyone,
                Level::Viewer,
                person,
            ));
        }
        assert_bound(&demote_statement(&id));
    }

    #[test]
    fn a_grant_change_holds_the_shared_row_and_reads_the_grants_without_gap_locks() {
        let id = board();

        assert!(lock_statement(Shared::Dashboard(&id)).sql.ends_with(
            "FROM dashboards\nWHERE insight_tenant_id = {tenant} AND id = ? FOR UPDATE"
        ));
        assert!(
            lock_statement(Shared::Folder(FolderId::new()))
                .sql
                .ends_with(
                    "FROM folders\nWHERE insight_tenant_id = {tenant} AND id = ? FOR UPDATE"
                )
        );
        assert!(
            !EDITOR_GRANTS.contains("LOCK IN SHARE MODE") && !EDITOR_GRANTS.contains("FOR UPDATE"),
            "a locking read of the grants would gap-lock other dashboards': {EDITOR_GRANTS}"
        );
    }

    #[test]
    fn demotion_never_touches_an_ownerless_dashboard_s_entries() {
        assert!(
            DEMOTE_ENTRIES
                .contains("JOIN dashboards placed ON placed.insight_tenant_id = {tenant}\nAND placed.id = folder_entries.dashboard"),
            "{DEMOTE_ENTRIES}"
        );
        assert!(
            DEMOTE_ENTRIES.contains("AND placed.owner_person_id IS NOT NULL"),
            "{DEMOTE_ENTRIES}"
        );
    }
}
