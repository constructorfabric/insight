use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::NaiveDateTime;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbBackend, FromQueryResult, Statement,
    TransactionTrait,
};
use serde_json::Value;

use super::catalog_write::{seed_builtins, write_changes};
use super::changes::catalog_changes;
use super::{ConfigMeta, NewRun, ScoringStore, StoreError, StoredConfig, StoredRun};
use crate::v3::domain::access::TenantId;
use crate::v3::domain::scoring::SEED_RULE_ID;
use crate::v3::store::scoring_catalog::Catalog;
use crate::v3::store::{ByTenant, TENANT, bound};

const SELECT_ASSIGNMENTS: &str = "SELECT id, person_id, role_id, kind, source,
            CAST(valid_from AS CHAR) AS valid_from,
            CAST(valid_to AS CHAR) AS valid_to
     FROM scoring_person_role WHERE insight_tenant_id = {tenant}";
const SELECT_CONFIG: &str =
    "SELECT role_id, CAST(version AS SIGNED) AS version, CAST(document AS CHAR) AS document,
            created_by, created_at
     FROM scoring_formula_version WHERE insight_tenant_id = {tenant} AND role_id = ?";
const RULE_HELD: &str =
    "SELECT id FROM scoring_main_role_rule WHERE insight_tenant_id = {tenant} AND id = ?";
const RUNS_PAST_KEPT: &str = "SELECT id FROM scoring_role_run WHERE insight_tenant_id = {tenant}
     ORDER BY created_at DESC, id DESC LIMIT 18446744073709551615 OFFSET ?";

#[derive(Debug, Clone)]
pub(crate) struct MariaScoring {
    db: DatabaseConnection,
    runs_kept: u64,
    tenant: TenantId,
    seeded: Arc<Mutex<HashSet<TenantId>>>,
}

impl crate::v3::store::Tenants<dyn ScoringStore> for MariaScoring {
    fn of(&self, tenant: TenantId) -> Arc<dyn ScoringStore> {
        Arc::new(Self {
            tenant,
            ..self.clone()
        })
    }
}

impl MariaScoring {
    #[cfg(test)]
    pub(crate) fn new(db: DatabaseConnection, runs_kept: u64, tenant: TenantId) -> Self {
        Self {
            db,
            runs_kept,
            tenant,
            seeded: Arc::default(),
        }
    }

    pub(crate) fn tenants(
        db: DatabaseConnection,
        runs_kept: u64,
    ) -> ByTenant<impl Fn(TenantId) -> Arc<dyn ScoringStore> + Send + Sync> {
        let seeded: Arc<Mutex<HashSet<TenantId>>> = Arc::default();

        ByTenant(move |tenant| {
            Arc::new(Self {
                db: db.clone(),
                runs_kept,
                tenant,
                seeded: Arc::clone(&seeded),
            }) as Arc<dyn ScoringStore>
        })
    }

    fn bound(&self, statement: Statement) -> Statement {
        bound(self.tenant, statement)
    }

    fn remember_seeded(&self, seeded: bool) {
        let mut known = self
            .seeded
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if seeded {
            known.insert(self.tenant);
        } else {
            known.remove(&self.tenant);
        }
    }

    async fn builtins(&self) -> Result<(), StoreError> {
        let known = self
            .seeded
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&self.tenant);
        if known {
            return Ok(());
        }
        let held = self
            .db
            .query_one_raw(self.bound(Statement::from_sql_and_values(
                DbBackend::MySql,
                RULE_HELD,
                [SEED_RULE_ID.to_string().into()],
            )))
            .await
            .map_err(failed)?;
        if held.is_none() {
            seed_builtins(&self.db, self.tenant).await?;
        }
        self.remember_seeded(true);
        Ok(())
    }
}

#[derive(Debug, FromQueryResult)]
struct VersionOnly {
    version: Option<i64>,
}

#[derive(Debug, FromQueryResult)]
struct ConfigRow {
    role_id: String,
    version: i64,
    document: String,
    created_by: String,
    created_at: NaiveDateTime,
}

#[derive(Debug, FromQueryResult)]
struct MetaRow {
    version: i64,
    created_by: String,
    created_at: NaiveDateTime,
}

#[derive(Debug, FromQueryResult)]
struct RunRow {
    id: String,
    document: String,
    created_by: String,
    created_at: NaiveDateTime,
}

#[async_trait]
impl ScoringStore for MariaScoring {
    async fn insert_config(
        &self,
        role_id: uuid::Uuid,
        formula_id: uuid::Uuid,
        document: &Value,
        by: &str,
        expected: Option<u64>,
    ) -> Result<u64, StoreError> {
        let body = serde_json::to_string(document).map_err(|error| {
            tracing::error!(%error, "a scoring formula could not be encoded");
            StoreError::Failed
        })?;
        let transaction = self.begin_write().await?;
        let current = VersionOnly::find_by_statement(
            self.bound(Statement::from_sql_and_values(
                DatabaseBackend::MySql,
                "SELECT CAST(MAX(version) AS SIGNED) AS version FROM scoring_formula_version
             WHERE insight_tenant_id = {tenant} AND role_id = ?"
                    .to_owned(),
                [role_id.to_string().into()],
            )),
        )
        .one(&transaction)
        .await
        .map_err(failed)?
        .and_then(|row| row.version)
        .unwrap_or(0);
        let current_version = u64::try_from(current).map_err(|_| StoreError::Failed)?;
        if let Some(expected) = expected
            && expected != current_version
        {
            return Err(StoreError::Conflict);
        }
        let version = current_version.saturating_add(1);
        let stored = i64::try_from(version).map_err(|_| StoreError::Failed)?;
        transaction
            .execute_raw(self.bound(Statement::from_sql_and_values(
                DbBackend::MySql,
                "INSERT INTO scoring_formula_version
                    (insight_tenant_id, id, role_id, version, document, created_by, created_at)
                 VALUES ({tenant}, ?, ?, ?, ?, ?, UTC_TIMESTAMP(6))",
                [
                    uuid::Uuid::now_v7().to_string().into(),
                    role_id.to_string().into(),
                    stored.into(),
                    body.into(),
                    by.into(),
                ],
            )))
            .await
            .map_err(failed)?;
        change_catalog(
            &transaction,
            self.tenant,
            Assignments::None,
            |catalog, _| {
                let differs = catalog
                    .roles
                    .iter()
                    .any(|role| role.id == role_id && role.formula_id != Some(formula_id));
                if differs {
                    catalog.update_role(
                        role_id,
                        None,
                        &crate::v3::store::scoring_catalog::FormulaLink::Set(Some(formula_id)),
                    )?;
                }
                Ok(())
            },
        )
        .await?;
        transaction.commit().await.map_err(failed)?;
        Ok(version)
    }

    async fn config(
        &self,
        role_id: uuid::Uuid,
        version: u64,
    ) -> Result<Option<StoredConfig>, StoreError> {
        let version = i64::try_from(version).map_err(|_| StoreError::Failed)?;
        self.builtins().await?;
        let row = ConfigRow::find_by_statement(self.bound(Statement::from_sql_and_values(
            DbBackend::MySql,
            format!("{SELECT_CONFIG} AND version = ?"),
            [role_id.to_string().into(), version.into()],
        )))
        .one(&self.db)
        .await
        .map_err(failed)?;
        row.map(config_of).transpose()
    }

    async fn latest_config(&self, role_id: uuid::Uuid) -> Result<Option<StoredConfig>, StoreError> {
        self.builtins().await?;
        let row = ConfigRow::find_by_statement(self.bound(Statement::from_sql_and_values(
            DatabaseBackend::MySql,
            format!("{SELECT_CONFIG} ORDER BY version DESC LIMIT 1"),
            [role_id.to_string().into()],
        )))
        .one(&self.db)
        .await
        .map_err(failed)?;
        row.map(config_of).transpose()
    }

    async fn linked_config(
        &self,
        role_id: uuid::Uuid,
        formula_id: uuid::Uuid,
    ) -> Result<Option<StoredConfig>, StoreError> {
        self.builtins().await?;
        linked_config(&self.db, self.tenant, role_id, formula_id).await
    }

    async fn list_configs(&self, role_id: uuid::Uuid) -> Result<Vec<ConfigMeta>, StoreError> {
        self.builtins().await?;
        let rows = MetaRow::find_by_statement(
            self.bound(Statement::from_sql_and_values(
                DatabaseBackend::MySql,
                "SELECT CAST(version AS SIGNED) AS version, created_by, created_at
             FROM scoring_formula_version
             WHERE insight_tenant_id = {tenant} AND role_id = ? ORDER BY version DESC"
                    .to_owned(),
                [role_id.to_string().into()],
            )),
        )
        .all(&self.db)
        .await
        .map_err(failed)?;
        rows.into_iter()
            .map(|row| {
                Ok(ConfigMeta {
                    version: u64::try_from(row.version).map_err(|_| StoreError::Failed)?,
                    created_by: row.created_by,
                    created_at: row.created_at,
                })
            })
            .collect()
    }

    #[cfg(test)]
    async fn insert_run(
        &self,
        id: &str,
        document: &super::EncodedRun,
        by: &str,
    ) -> Result<(), StoreError> {
        let transaction = self.begin_write().await?;

        self.store_run(&transaction, NewRun { id, document, by })
            .await?;
        transaction.commit().await.map_err(failed)?;
        Ok(())
    }

    async fn publish_run(
        &self,
        resolved: &[crate::v3::domain::scoring::roles::ResolvedMain],
        on: chrono::NaiveDate,
        run: NewRun<'_>,
    ) -> Result<(), StoreError> {
        let transaction = self.begin_write().await?;

        change_catalog(
            &transaction,
            self.tenant,
            Assignments::Open,
            |catalog, run_published| {
                catalog.apply_resolutions(resolved, on, run_published);
                Ok(())
            },
        )
        .await?;
        self.store_run(&transaction, run).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(())
    }

    async fn latest_run(&self) -> Result<Option<StoredRun>, StoreError> {
        let row = RunRow::find_by_statement(
            self.bound(Statement::from_string(
                DatabaseBackend::MySql,
                "SELECT id, CAST(document AS CHAR) AS document, created_by, created_at
             FROM scoring_role_run WHERE insight_tenant_id = {tenant}
             ORDER BY created_at DESC, id DESC LIMIT 1"
                    .to_owned(),
            )),
        )
        .one(&self.db)
        .await
        .map_err(failed)?;
        row.map(run_of).transpose()
    }

    async fn has_run(&self) -> Result<bool, StoreError> {
        run_exists(&self.db, self.tenant).await
    }

    async fn delete_role(
        &self,
        role_id: uuid::Uuid,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError> {
        self.mutate(Assignments::Open, |catalog| {
            catalog.delete_role(role_id, on)
        })
        .await
    }

    async fn list_roles(
        &self,
    ) -> Result<Vec<crate::v3::store::scoring_catalog::RoleRecord>, StoreError> {
        self.builtins().await?;
        Ok(load_catalog(&self.db, self.tenant, Assignments::None)
            .await?
            .roles)
    }

    async fn create_role(
        &self,
        name: &str,
    ) -> Result<crate::v3::store::scoring_catalog::RoleRecord, StoreError> {
        self.mutate(Assignments::None, |catalog| catalog.create_role(name))
            .await
    }

    async fn update_role(
        &self,
        id: uuid::Uuid,
        name: Option<&str>,
        formula: crate::v3::store::scoring_catalog::FormulaLink,
    ) -> Result<crate::v3::store::scoring_catalog::RoleRecord, StoreError> {
        let stored = match formula {
            crate::v3::store::scoring_catalog::FormulaLink::Set(Some(formula_id)) => {
                self.builtins().await?;
                linked_config(&self.db, self.tenant, id, formula_id)
                    .await?
                    .is_some()
            }
            crate::v3::store::scoring_catalog::FormulaLink::Set(None)
            | crate::v3::store::scoring_catalog::FormulaLink::Unchanged => true,
        };

        self.mutate(Assignments::None, |catalog| {
            catalog.require_stored_formula(id, stored)?;
            catalog.update_role(id, name, &formula)
        })
        .await
    }

    async fn rule(&self) -> Result<crate::v3::domain::scoring::roles::MainRoleRule, StoreError> {
        self.builtins().await?;
        Ok(load_catalog(&self.db, self.tenant, Assignments::None)
            .await?
            .rule)
    }

    async fn save_rule(
        &self,
        rule: &crate::v3::domain::scoring::roles::MainRoleRule,
    ) -> Result<(), StoreError> {
        self.mutate(Assignments::None, |catalog| {
            catalog.rule = rule.clone();
            Ok(())
        })
        .await
    }

    #[cfg(test)]
    async fn assignments(
        &self,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError> {
        Ok(load_catalog(&self.db, self.tenant, Assignments::All)
            .await?
            .assignments)
    }

    async fn open_assignments(
        &self,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError> {
        read_assignments(&self.db, self.tenant, Assignments::Open).await
    }

    async fn open_assignments_of(
        &self,
        person_id: &str,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError> {
        read_assignments(&self.db, self.tenant, Assignments::OpenOf(person_id.trim())).await
    }

    async fn person_assignments(
        &self,
        person_id: &str,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError> {
        read_assignments(&self.db, self.tenant, Assignments::Of(person_id.trim())).await
    }

    async fn set_main(
        &self,
        person_id: &str,
        role_id: Option<uuid::Uuid>,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError> {
        self.mutate_with_runs(
            Assignments::Of(person_id.trim()),
            |catalog, run_published| catalog.set_main(person_id, role_id, on, run_published),
        )
        .await
    }

    async fn clear_main(&self, person_id: &str) -> Result<bool, StoreError> {
        self.mutate(Assignments::Of(person_id.trim()), |catalog| {
            catalog.clear_main(person_id)
        })
        .await
    }

    async fn add_additional(
        &self,
        person_id: &str,
        role_id: uuid::Uuid,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError> {
        self.mutate(Assignments::Of(person_id.trim()), |catalog| {
            catalog.add_additional(person_id, role_id, on)
        })
        .await
    }

    async fn remove_additional(
        &self,
        person_id: &str,
        role_id: uuid::Uuid,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError> {
        self.mutate(Assignments::Of(person_id.trim()), |catalog| {
            catalog.remove_additional(person_id, role_id, on)
        })
        .await
    }

    #[cfg(test)]
    async fn save_assignments(
        &self,
        rows: Vec<crate::v3::domain::scoring::roles::PersonRole>,
    ) -> Result<(), StoreError> {
        self.mutate(Assignments::All, |catalog| {
            catalog.save_assignments(rows);
            Ok(())
        })
        .await
    }

    #[cfg(test)]
    async fn apply_resolutions(
        &self,
        resolved: &[crate::v3::domain::scoring::roles::ResolvedMain],
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError> {
        self.mutate_with_runs(Assignments::Open, |catalog, run_published| {
            catalog.apply_resolutions(resolved, on, run_published);
            Ok(())
        })
        .await
    }
}

#[derive(Debug, Clone, Copy)]
enum Assignments<'a> {
    None,
    Of(&'a str),
    Open,
    OpenOf(&'a str),
    #[cfg(test)]
    All,
}

impl MariaScoring {
    async fn begin_write(&self) -> Result<sea_orm::DatabaseTransaction, StoreError> {
        self.builtins().await?;
        let transaction = self.db.begin().await.map_err(failed)?;

        // INVARIANT: each write locks the tenant's one rule row, by its full
        // key, before its first read. This lock puts the tenant's role writes
        // and runs in one order and leaves other tenants' rows unlocked.
        let held = transaction
            .query_one_raw(self.bound(Statement::from_sql_and_values(
                DatabaseBackend::MySql,
                format!("{RULE_HELD} FOR UPDATE"),
                [SEED_RULE_ID.to_string().into()],
            )))
            .await
            .map_err(failed)?;
        if held.is_none() {
            self.remember_seeded(false);
            tracing::error!(tenant = %self.tenant, "the tenant holds no main role rule to lock");
            return Err(StoreError::Failed);
        }
        Ok(transaction)
    }

    async fn mutate<T>(
        &self,
        scope: Assignments<'_>,
        change: impl FnOnce(&mut Catalog) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.mutate_with_runs(scope, |catalog, _| change(catalog))
            .await
    }

    async fn mutate_with_runs<T>(
        &self,
        scope: Assignments<'_>,
        change: impl FnOnce(&mut Catalog, bool) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let transaction = self.begin_write().await?;

        let result = change_catalog(&transaction, self.tenant, scope, change).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(result)
    }

    async fn store_run(
        &self,
        conn: &impl ConnectionTrait,
        run: NewRun<'_>,
    ) -> Result<(), StoreError> {
        conn.execute_raw(self.bound(Statement::from_sql_and_values(
            DbBackend::MySql,
            "INSERT INTO scoring_role_run (insight_tenant_id, id, document, created_by, created_at)
             VALUES ({tenant}, ?, ?, ?, UTC_TIMESTAMP(6))",
            [run.id.into(), run.document.as_str().into(), run.by.into()],
        )))
        .await
        .map_err(failed)?;
        let past: Vec<sea_orm::Value> = conn
            .query_all_raw(self.bound(Statement::from_sql_and_values(
                DbBackend::MySql,
                RUNS_PAST_KEPT,
                [self.runs_kept.into()],
            )))
            .await
            .map_err(failed)?
            .iter()
            .map(|row| row.try_get::<String>("", "id").map(Into::into))
            .collect::<Result<_, _>>()
            .map_err(failed)?;
        if past.is_empty() {
            return Ok(());
        }
        let marks = vec!["?"; past.len()].join(", ");
        conn.execute_raw(self.bound(Statement::from_sql_and_values(
            DbBackend::MySql,
            format!(
                "DELETE FROM scoring_role_run WHERE insight_tenant_id = {TENANT} AND id IN ({marks})"
            ),
            past,
        )))
        .await
        .map_err(failed)?;
        Ok(())
    }
}

async fn change_catalog<T>(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
    scope: Assignments<'_>,
    change: impl FnOnce(&mut Catalog, bool) -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let run_published = run_exists(conn, tenant).await?;
    let stored = load_catalog(conn, tenant, scope).await?;
    let mut catalog = stored.clone();

    let result = change(&mut catalog, run_published)?;

    write_changes(conn, tenant, &catalog_changes(&stored, &catalog)).await?;
    Ok(result)
}

async fn linked_config(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
    role_id: uuid::Uuid,
    formula_id: uuid::Uuid,
) -> Result<Option<StoredConfig>, StoreError> {
    let row = ConfigRow::find_by_statement(bound(
        tenant,
        Statement::from_sql_and_values(
            DatabaseBackend::MySql,
            format!(
                "{SELECT_CONFIG} AND LOWER(JSON_VALUE(document, '$.id')) = ?
                 ORDER BY version DESC LIMIT 1"
            ),
            [role_id.to_string().into(), formula_id.to_string().into()],
        ),
    ))
    .one(conn)
    .await
    .map_err(failed)?;

    row.map(config_of).transpose()
}

fn config_of(row: ConfigRow) -> Result<StoredConfig, StoreError> {
    Ok(StoredConfig {
        role_id: uuid::Uuid::parse_str(&row.role_id).map_err(|_| StoreError::Failed)?,
        version: u64::try_from(row.version).map_err(|_| StoreError::Failed)?,
        document: serde_json::from_str(&row.document).map_err(|error| {
            tracing::error!(%error, "a stored scoring config is not json");
            StoreError::Failed
        })?,
        created_by: row.created_by,
        created_at: row.created_at,
    })
}

fn run_of(row: RunRow) -> Result<StoredRun, StoreError> {
    Ok(StoredRun {
        id: row.id,
        document: serde_json::from_str(&row.document).map_err(|error| {
            tracing::error!(%error, "a stored scoring run is not json");
            StoreError::Failed
        })?,
        created_by: row.created_by,
        created_at: row.created_at,
    })
}

pub(super) fn failed(error: impl std::fmt::Display) -> StoreError {
    tracing::error!(%error, "a scoring store query failed");
    StoreError::Failed
}

#[derive(Debug, FromQueryResult)]
pub(super) struct RoleSql {
    id: String,
    name: String,
    formula_id: Option<String>,
}

#[derive(Debug, FromQueryResult)]
pub(super) struct AssignmentSql {
    id: String,
    person_id: String,
    role_id: Option<String>,
    kind: String,
    source: String,
    valid_from: Option<String>,
    valid_to: Option<String>,
}

#[derive(Debug, FromQueryResult)]
pub(super) struct RuleSql {
    pub(super) id: String,
    pub(super) source: Option<String>,
    pub(super) field_name: Option<String>,
    pub(super) cases: String,
    pub(super) default_role_id: Option<String>,
}

async fn run_exists(conn: &impl ConnectionTrait, tenant: TenantId) -> Result<bool, StoreError> {
    let found = conn
        .query_one_raw(bound(
            tenant,
            Statement::from_string(
                DatabaseBackend::MySql,
                "SELECT 1 FROM scoring_role_run WHERE insight_tenant_id = {tenant} LIMIT 1"
                    .to_owned(),
            ),
        ))
        .await
        .map_err(failed)?;

    Ok(found.is_some())
}

async fn load_catalog(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
    scope: Assignments<'_>,
) -> Result<Catalog, StoreError> {
    let roles = RoleSql::find_by_statement(bound(
        tenant,
        Statement::from_string(
            DatabaseBackend::MySql,
            "SELECT id, name, formula_id FROM scoring_role WHERE insight_tenant_id = {tenant}"
                .to_owned(),
        ),
    ))
    .all(conn)
    .await
    .map_err(failed)?;
    let assignments = load_assignments(conn, tenant, scope).await?;
    let rule = RuleSql::find_by_statement(bound(
        tenant,
        Statement::from_sql_and_values(
            DatabaseBackend::MySql,
            "SELECT id, source, field_name, CAST(cases AS CHAR) AS cases, default_role_id
             FROM scoring_main_role_rule WHERE insight_tenant_id = {tenant} AND id = ?",
            [SEED_RULE_ID.to_string().into()],
        ),
    ))
    .one(conn)
    .await
    .map_err(failed)?;
    catalog_of(roles, assignments, rule)
}

async fn load_assignments(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
    scope: Assignments<'_>,
) -> Result<Vec<AssignmentSql>, StoreError> {
    let statement = match scope {
        Assignments::None => return Ok(Vec::new()),
        Assignments::Of(person_id) => Statement::from_sql_and_values(
            DatabaseBackend::MySql,
            format!("{SELECT_ASSIGNMENTS} AND person_id = ? ORDER BY id"),
            [person_id.into()],
        ),
        Assignments::Open => Statement::from_string(
            DatabaseBackend::MySql,
            format!("{SELECT_ASSIGNMENTS} AND valid_to IS NULL ORDER BY id"),
        ),
        Assignments::OpenOf(person_id) => Statement::from_sql_and_values(
            DatabaseBackend::MySql,
            format!("{SELECT_ASSIGNMENTS} AND person_id = ? AND valid_to IS NULL ORDER BY id"),
            [person_id.into()],
        ),
        #[cfg(test)]
        Assignments::All => Statement::from_string(
            DatabaseBackend::MySql,
            format!("{SELECT_ASSIGNMENTS} ORDER BY id"),
        ),
    };

    AssignmentSql::find_by_statement(bound(tenant, statement))
        .all(conn)
        .await
        .map_err(failed)
}

async fn read_assignments(
    conn: &impl ConnectionTrait,
    tenant: TenantId,
    scope: Assignments<'_>,
) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError> {
    load_assignments(conn, tenant, scope)
        .await?
        .into_iter()
        .map(assignment_of)
        .collect()
}

pub(super) fn catalog_of(
    roles: Vec<RoleSql>,
    assignments: Vec<AssignmentSql>,
    rule: Option<RuleSql>,
) -> Result<Catalog, StoreError> {
    let roles = roles
        .into_iter()
        .map(|role| {
            Ok(crate::v3::store::scoring_catalog::RoleRecord {
                id: parse_id(&role.id)?,
                name: role.name,
                formula_id: role.formula_id.as_deref().map(parse_id).transpose()?,
            })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    let assignments = assignments
        .into_iter()
        .map(assignment_of)
        .collect::<Result<Vec<_>, StoreError>>()?;
    let rule = match rule {
        Some(rule) => rule_of(rule)?,
        None => return Err(StoreError::Failed),
    };
    Ok(Catalog {
        roles,
        assignments,
        rule,
    })
}

fn assignment_of(
    row: AssignmentSql,
) -> Result<crate::v3::domain::scoring::roles::PersonRole, StoreError> {
    Ok(crate::v3::domain::scoring::roles::PersonRole {
        id: parse_id(&row.id)?,
        person_id: row.person_id,
        role_id: row.role_id.as_deref().map(parse_id).transpose()?,
        kind: match row.kind.as_str() {
            "main" => crate::v3::domain::scoring::roles::RoleKind::Main,
            "additional" => crate::v3::domain::scoring::roles::RoleKind::Additional,
            _ => return Err(StoreError::Failed),
        },
        source: match row.source.as_str() {
            "admin" => crate::v3::domain::scoring::roles::RoleSource::Admin,
            "rule" => crate::v3::domain::scoring::roles::RoleSource::Rule,
            "default" => crate::v3::domain::scoring::roles::RoleSource::Default,
            _ => return Err(StoreError::Failed),
        },
        valid_from: row.valid_from.as_deref().map(parse_day).transpose()?,
        valid_to: row.valid_to.as_deref().map(parse_day).transpose()?,
    })
}

fn rule_of(row: RuleSql) -> Result<crate::v3::domain::scoring::roles::MainRoleRule, StoreError> {
    let cases: Vec<serde_json::Value> = serde_json::from_str(&row.cases).map_err(failed)?;
    let mut parsed = Vec::new();
    for case in cases {
        let Some(regex) = case.get("regex").and_then(serde_json::Value::as_str) else {
            return Err(StoreError::Failed);
        };
        let Some(role_id) = case.get("role_id").and_then(serde_json::Value::as_str) else {
            return Err(StoreError::Failed);
        };
        parsed.push(crate::v3::domain::scoring::roles::RoleCase {
            regex: regex.to_owned(),
            role_id: parse_id(role_id)?,
        });
    }
    Ok(crate::v3::domain::scoring::roles::MainRoleRule {
        id: parse_id(&row.id)?,
        source: row.source,
        field: row.field_name,
        cases: parsed,
        default_role_id: row.default_role_id.as_deref().map(parse_id).transpose()?,
    })
}

fn parse_id(value: &str) -> Result<uuid::Uuid, StoreError> {
    uuid::Uuid::parse_str(value.trim()).map_err(|_| StoreError::Failed)
}

fn parse_day(value: &str) -> Result<chrono::NaiveDate, StoreError> {
    let text = value.trim();
    let day = if text.len() >= 10 { &text[..10] } else { text };
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").map_err(|_| StoreError::Failed)
}
