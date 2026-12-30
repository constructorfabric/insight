mod catalog_write;
mod changes;
mod maria;
mod memory;

#[cfg(test)]
mod read_tests;
#[cfg(test)]
mod tenant_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod write_tests;

pub(crate) use maria::MariaScoring;
#[cfg(test)]
pub(crate) use memory::MemoryScoring;
pub(crate) use memory::MemoryScoringTenants;

use async_trait::async_trait;
use chrono::NaiveDateTime;
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Error)]
pub(crate) enum StoreError {
    #[error("the scoring store failed")]
    Failed,
    #[error("the scoring config version changed")]
    Conflict,
    #[error("the role was not found")]
    Missing,
    #[error("a role with that name exists")]
    NameTaken,
    #[error("the role name is not valid")]
    Invalid,
    #[error("the formula is not stored for the role")]
    UnknownFormula,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StoredConfig {
    pub(crate) role_id: uuid::Uuid,
    pub(crate) version: u64,
    pub(crate) document: Value,
    pub(crate) created_by: String,
    pub(crate) created_at: NaiveDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfigMeta {
    pub(crate) version: u64,
    pub(crate) created_by: String,
    pub(crate) created_at: NaiveDateTime,
}

#[derive(Debug)]
pub(crate) struct EncodedRun(String);

impl EncodedRun {
    pub(crate) fn encode(document: &Value) -> Result<Self, serde_json::Error> {
        serde_json::to_string(document).map(Self)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct NewRun<'a> {
    pub(crate) id: &'a str,
    pub(crate) document: &'a EncodedRun,
    pub(crate) by: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StoredRun {
    pub(crate) id: String,
    pub(crate) document: Value,
    pub(crate) created_by: String,
    pub(crate) created_at: NaiveDateTime,
}

#[async_trait]
pub(crate) trait ScoringStore: Send + Sync + std::fmt::Debug {
    async fn insert_config(
        &self,
        role_id: uuid::Uuid,
        formula_id: uuid::Uuid,
        document: &Value,
        by: &str,
        expected: Option<u64>,
    ) -> Result<u64, StoreError>;
    async fn config(
        &self,
        role_id: uuid::Uuid,
        version: u64,
    ) -> Result<Option<StoredConfig>, StoreError>;
    async fn latest_config(&self, role_id: uuid::Uuid) -> Result<Option<StoredConfig>, StoreError>;
    async fn linked_config(
        &self,
        role_id: uuid::Uuid,
        formula_id: uuid::Uuid,
    ) -> Result<Option<StoredConfig>, StoreError>;
    async fn list_configs(&self, role_id: uuid::Uuid) -> Result<Vec<ConfigMeta>, StoreError>;
    #[cfg(test)]
    async fn insert_run(&self, id: &str, document: &EncodedRun, by: &str)
    -> Result<(), StoreError>;
    async fn publish_run(
        &self,
        resolved: &[crate::v3::domain::scoring::roles::ResolvedMain],
        on: chrono::NaiveDate,
        run: NewRun<'_>,
    ) -> Result<(), StoreError>;
    async fn latest_run(&self) -> Result<Option<StoredRun>, StoreError>;
    async fn has_run(&self) -> Result<bool, StoreError>;
    async fn delete_role(
        &self,
        role_id: uuid::Uuid,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError>;
    async fn list_roles(
        &self,
    ) -> Result<Vec<crate::v3::store::scoring_catalog::RoleRecord>, StoreError>;
    async fn create_role(
        &self,
        name: &str,
    ) -> Result<crate::v3::store::scoring_catalog::RoleRecord, StoreError>;
    async fn update_role(
        &self,
        id: uuid::Uuid,
        name: Option<&str>,
        formula: crate::v3::store::scoring_catalog::FormulaLink,
    ) -> Result<crate::v3::store::scoring_catalog::RoleRecord, StoreError>;
    async fn rule(&self) -> Result<crate::v3::domain::scoring::roles::MainRoleRule, StoreError>;
    async fn save_rule(
        &self,
        rule: &crate::v3::domain::scoring::roles::MainRoleRule,
    ) -> Result<(), StoreError>;
    #[cfg(test)]
    async fn assignments(
        &self,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError>;
    async fn open_assignments(
        &self,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError>;
    async fn open_assignments_of(
        &self,
        person_id: &str,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError>;
    async fn person_assignments(
        &self,
        person_id: &str,
    ) -> Result<Vec<crate::v3::domain::scoring::roles::PersonRole>, StoreError>;
    async fn set_main(
        &self,
        person_id: &str,
        role_id: Option<uuid::Uuid>,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError>;
    async fn clear_main(&self, person_id: &str) -> Result<bool, StoreError>;
    async fn add_additional(
        &self,
        person_id: &str,
        role_id: uuid::Uuid,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError>;
    async fn remove_additional(
        &self,
        person_id: &str,
        role_id: uuid::Uuid,
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError>;
    #[cfg(test)]
    async fn save_assignments(
        &self,
        rows: Vec<crate::v3::domain::scoring::roles::PersonRole>,
    ) -> Result<(), StoreError>;
    #[cfg(test)]
    async fn apply_resolutions(
        &self,
        resolved: &[crate::v3::domain::scoring::roles::ResolvedMain],
        on: chrono::NaiveDate,
    ) -> Result<(), StoreError>;
}
