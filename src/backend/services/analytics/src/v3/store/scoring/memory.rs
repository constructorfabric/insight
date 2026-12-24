use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use serde_json::Value;

use super::{ConfigMeta, NewRun, ScoringStore, StoreError, StoredConfig, StoredRun};
use crate::v3::domain::access::TenantId;

#[derive(Debug, Default)]
pub(super) struct MemoryState {
    configs: Vec<StoredConfig>,
    pub(super) runs: Vec<StoredRun>,
    catalog: crate::v3::store::scoring_catalog::Catalog,
}

impl MemoryState {
    fn keep_run(&mut self, run: StoredRun, runs_kept: u64) {
        self.runs.push(run);

        let kept = usize::try_from(runs_kept).unwrap_or(usize::MAX);
        let excess = self.runs.len().saturating_sub(kept);
        self.runs.drain(..excess);
    }
}

fn holds(config: &StoredConfig, formula_id: uuid::Uuid) -> bool {
    config
        .document
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| uuid::Uuid::parse_str(id).ok())
        == Some(formula_id)
}

fn stored_run(run: NewRun<'_>) -> Result<StoredRun, StoreError> {
    let document = serde_json::from_str(run.document.as_str()).map_err(|error| {
        tracing::error!(%error, "a scoring run is not json");
        StoreError::Failed
    })?;

    Ok(StoredRun {
        id: run.id.to_owned(),
        document,
        created_by: run.by.to_owned(),
        created_at: chrono::DateTime::UNIX_EPOCH.naive_utc(),
    })
}

#[derive(Debug, Clone)]
pub(crate) struct MemoryScoring {
    state: Arc<Mutex<BTreeMap<TenantId, MemoryState>>>,
    tenant: TenantId,
    runs_kept: u64,
}

#[cfg(test)]
impl Default for MemoryScoring {
    fn default() -> Self {
        Self::new(TenantId::TEST)
    }
}

/// The rows of every tenant, before a view picks one.
#[derive(Debug, Default)]
pub(crate) struct MemoryScoringTenants {
    state: Arc<Mutex<BTreeMap<TenantId, MemoryState>>>,
}

impl crate::v3::store::Tenants<dyn ScoringStore> for MemoryScoringTenants {
    fn of(&self, tenant: TenantId) -> Arc<dyn ScoringStore> {
        Arc::new(MemoryScoring {
            state: Arc::clone(&self.state),
            tenant,
            runs_kept: crate::v3::domain::scoring::DEFAULT_RUNS_KEPT,
        })
    }
}

impl crate::v3::store::Tenants<dyn ScoringStore> for MemoryScoring {
    fn of(&self, tenant: TenantId) -> Arc<dyn ScoringStore> {
        Arc::new(self.scoped(tenant))
    }
}

pub(super) struct TenantState<'a> {
    all: MutexGuard<'a, BTreeMap<TenantId, MemoryState>>,
    tenant: TenantId,
}

impl std::ops::Deref for TenantState<'_> {
    type Target = MemoryState;

    fn deref(&self) -> &MemoryState {
        self.all
            .get(&self.tenant)
            .unwrap_or_else(|| panic!("lock() inserts the tenant's state"))
    }
}

impl std::ops::DerefMut for TenantState<'_> {
    fn deref_mut(&mut self) -> &mut MemoryState {
        self.all.entry(self.tenant).or_default()
    }
}

impl MemoryScoring {
    #[cfg(test)]
    pub(crate) fn new(tenant: TenantId) -> Self {
        Self::keeping(crate::v3::domain::scoring::DEFAULT_RUNS_KEPT, tenant)
    }

    #[cfg(test)]
    pub(crate) fn keeping(runs_kept: u64, tenant: TenantId) -> Self {
        Self {
            state: Arc::default(),
            tenant,
            runs_kept,
        }
    }

    /// The same rows, seen as `tenant`.
    pub(crate) fn scoped(&self, tenant: TenantId) -> Self {
        Self {
            tenant,
            ..self.clone()
        }
    }

    pub(super) fn lock(&self) -> TenantState<'_> {
        let mut all = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        all.entry(self.tenant).or_default();

        TenantState {
            all,
            tenant: self.tenant,
        }
    }

    fn rows(
        &self,
        wanted: impl Fn(&crate::v3::domain::scoring::roles::PersonRole) -> bool,
    ) -> Vec<crate::v3::domain::scoring::roles::PersonRole> {
        self.lock()
            .catalog
            .assignments
            .iter()
            .filter(|row| wanted(row))
            .cloned()
            .collect()
    }
}

#[async_trait]
impl ScoringStore for MemoryScoring {
    async fn insert_config(
        &self,
        role_id: uuid::Uuid,
        formula_id: uuid::Uuid,
        document: &Value,
        by: &str,
        expected: Option<u64>,
    ) -> Result<u64, StoreError> {
        let mut state = self.lock();
        let current = state
            .configs
            .iter()
            .filter(|config| config.role_id == role_id)
            .map(|config| config.version)
            .max()
            .unwrap_or(0);
        if let Some(expected) = expected
            && expected != current
        {
            return Err(StoreError::Conflict);
        }
        let version = current.saturating_add(1);
        let link = crate::v3::store::scoring_catalog::FormulaLink::Set(Some(formula_id));
        let differs = state
            .catalog
            .roles
            .iter()
            .any(|role| role.id == role_id && role.formula_id != Some(formula_id));
        if differs {
            state.catalog.update_role(role_id, None, &link)?;
        }
        state.configs.push(StoredConfig {
            role_id,
            version,
            document: document.clone(),
            created_by: by.to_owned(),
            created_at: chrono::DateTime::UNIX_EPOCH.naive_utc(),
        });
        Ok(version)
    }

    async fn config(
        &self,
        role_id: uuid::Uuid,
        version: u64,
    ) -> Result<Option<StoredConfig>, StoreError> {
        Ok(self
            .lock()
            .configs
            .iter()
            .find(|config| config.role_id == role_id && config.version == version)
            .cloned())
    }

    async fn latest_config(&self, role_id: uuid::Uuid) -> Result<Option<StoredConfig>, StoreError> {
        Ok(self
            .lock()
            .configs
            .iter()
            .filter(|config| config.role_id == role_id)
            .max_by_key(|config| config.version)
            .cloned())
    }

    async fn linked_config(
        &self,
        role_id: uuid::Uuid,
        formula_id: uuid::Uuid,
    ) -> Result<Option<StoredConfig>, StoreError> {
        Ok(self
            .lock()
            .configs
            .iter()
            .filter(|config| config.role_id == role_id && holds(config, formula_id))
            .max_by_key(|config| config.version)
            .cloned())
    }

    async fn list_configs(&self, role_id: uuid::Uuid) -> Result<Vec<ConfigMeta>, StoreError> {
        let mut listed: Vec<ConfigMeta> = self
            .lock()
            .configs
            .iter()
            .filter(|config| config.role_id == role_id)
            .map(|config| ConfigMeta {
                version: config.version,
                created_by: config.created_by.clone(),
                created_at: config.created_at,
            })
            .collect();
        listed.reverse();
        Ok(listed)
    }

    #[cfg(test)]
    async fn insert_run(
        &self,
        id: &str,
        document: &super::EncodedRun,
        by: &str,
    ) -> Result<(), StoreError> {
        let run = stored_run(NewRun { id, document, by })?;

        self.lock().keep_run(run, self.runs_kept);
        Ok(())
    }

    async fn publish_run(
        &self,
        resolved: &[crate::v3::domain::scoring::roles::ResolvedMain],
        on: chrono::NaiveDate,
        run: NewRun<'_>,
    ) -> Result<(), StoreError> {
        let run = stored_run(run)?;

        let mut state = self.lock();
        let run_published = !state.runs.is_empty();
        state.catalog.apply_resolutions(resolved, on, run_published);
        state.keep_run(run, self.runs_kept);
        Ok(())
    }

    async fn latest_run(&self) -> Result<Option<StoredRun>, StoreError> {
        Ok(self.lock().runs.last().cloned())
    }

    async fn has_run(&self) -> Result<bool, StoreError> {
        Ok(!self.lock().runs.is_empty())
    }

    async fn delete_role(
        &self,
        role_id: uuid::Uuid,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError> {
        self.lock().catalog.delete_role(role_id, on)
    }

    async fn list_roles(
        &self,
    ) -> Result<Vec<crate::v3::store::scoring_catalog::RoleRecord>, StoreError> {
        Ok(self.lock().catalog.roles.clone())
    }

    async fn create_role(
        &self,
        name: &str,
    ) -> Result<crate::v3::store::scoring_catalog::RoleRecord, StoreError> {
        self.lock().catalog.create_role(name)
    }

    async fn update_role(
        &self,
        id: uuid::Uuid,
        name: Option<&str>,
        formula: crate::v3::store::scoring_catalog::FormulaLink,
    ) -> Result<crate::v3::store::scoring_catalog::RoleRecord, StoreError> {
        let mut state = self.lock();
        if let crate::v3::store::scoring_catalog::FormulaLink::Set(Some(formula_id)) = formula {
            let stored = state
                .configs
                .iter()
                .any(|config| config.role_id == id && holds(config, formula_id));
            state.catalog.require_stored_formula(id, stored)?;
        }

        state.catalog.update_role(id, name, &formula)
    }

    async fn rule(&self) -> Result<crate::v3::domain::scoring::roles::MainRoleRule, StoreError> {
        Ok(self.lock().catalog.rule.clone())
    }

    async fn save_rule(
        &self,
        rule: &crate::v3::domain::scoring::roles::MainRoleRule,
    ) -> Result<(), StoreError> {
        self.lock().catalog.rule = rule.clone();
        Ok(())
    }

    #[cfg(test)]
    async fn assignments(
        &self,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError> {
        Ok(self.lock().catalog.assignments.clone())
    }

    async fn open_assignments(
        &self,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError> {
        Ok(self.rows(|row| row.valid_to.is_none()))
    }

    async fn open_assignments_of(
        &self,
        person_id: &str,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError> {
        let person_id = person_id.trim();

        Ok(self.rows(|row| row.person_id == person_id && row.valid_to.is_none()))
    }

    async fn person_assignments(
        &self,
        person_id: &str,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError> {
        let person_id = person_id.trim();

        Ok(self.rows(|row| row.person_id == person_id))
    }

    async fn set_main(
        &self,
        person_id: &str,
        role_id: Option<uuid::Uuid>,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError> {
        let mut state = self.lock();
        let run_published = !state.runs.is_empty();

        state
            .catalog
            .set_main(person_id, role_id, on, run_published)
    }

    async fn clear_main(&self, person_id: &str) -> Result<bool, StoreError> {
        self.lock().catalog.clear_main(person_id)
    }

    async fn add_additional(
        &self,
        person_id: &str,
        role_id: uuid::Uuid,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError> {
        self.lock().catalog.add_additional(person_id, role_id, on)
    }

    async fn remove_additional(
        &self,
        person_id: &str,
        role_id: uuid::Uuid,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError> {
        self.lock()
            .catalog
            .remove_additional(person_id, role_id, on)
    }

    #[cfg(test)]
    async fn save_assignments(
        &self,
        rows: Vec<crate::v3::domain::scoring::roles::PersonRole>,
    ) -> Result<(), StoreError> {
        self.lock().catalog.save_assignments(rows);
        Ok(())
    }

    #[cfg(test)]
    async fn apply_resolutions(
        &self,
        resolved: &[crate::v3::domain::scoring::roles::ResolvedMain],
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError> {
        let mut state = self.lock();
        let run_published = !state.runs.is_empty();

        state.catalog.apply_resolutions(resolved, on, run_published);
        Ok(())
    }
}
