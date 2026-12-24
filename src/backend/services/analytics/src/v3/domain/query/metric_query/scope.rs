use super::MetricQueryError;
use super::people::{People, PersonHandle};
use crate::v3::domain::access::TenantId;

pub(crate) const TENANT_COLUMN: &str = "insight_tenant_id";
const BRONZE_PREFIX: &str = "bronze";
const COMPUTED_COLUMNS: &str =
    "asterisk_include_materialized_columns = 1, asterisk_include_alias_columns = 1";
const CLOSED_DATABASES: &[&str] = &["staging", "system", "information_schema"];

/// What one tenant's metric query may read: the rows of `tenant` in any table
/// outside bronze and the system databases, and in the tenant's own datasets.
#[derive(Debug, Clone)]
pub(crate) struct QueryScope {
    tenant: TenantId,
    people: People,
    datasets_database: String,
}

/// Whether no metric may read `database`, whatever the tenant.
pub(crate) fn is_closed(database: &str) -> bool {
    let lowered = database.to_ascii_lowercase();

    lowered.starts_with(BRONZE_PREFIX) || CLOSED_DATABASES.contains(&lowered.as_str())
}

impl QueryScope {
    pub(crate) fn new(
        tenant: TenantId,
        people: People,
        datasets_database: impl Into<String>,
    ) -> Self {
        Self {
            tenant,
            people,
            datasets_database: datasets_database.into(),
        }
    }

    #[cfg(test)]
    pub(crate) fn test() -> Self {
        Self::new(TenantId::TEST, People::new("identity"), "insight_datasets")
    }

    #[cfg(test)]
    pub(crate) fn over_identity(database: &str) -> Self {
        Self::new(TenantId::TEST, People::new(database), "insight_datasets")
    }

    #[cfg(test)]
    pub(crate) fn of_tenant(tenant: TenantId) -> Self {
        Self::new(tenant, People::new("identity"), "insight_datasets")
    }

    pub(crate) fn tenant(&self) -> TenantId {
        self.tenant
    }

    pub(super) fn persons(&self) -> (&str, &'static str) {
        self.people.persons()
    }

    pub(super) fn prelude(&self, handles: &[PersonHandle]) -> Result<String, MetricQueryError> {
        self.people.prelude(handles, &self.rows_predicate())
    }

    /// Refuses bronze and staging, which may hold uncleaned data, and the
    /// system databases. A dataset is read through its `dataset` name, which the
    /// tenant's own datasets resolve. Whether the table can be cut to the
    /// tenant is the runner's check (`MetricRunner::engine_of`).
    pub(super) fn admits(&self, database: Option<&str>) -> Result<(), MetricQueryError> {
        let Some(database) = database else {
            return Ok(());
        };
        if is_closed(database) || database == self.datasets_database {
            return Err(MetricQueryError::OutsideScope(database.to_owned()));
        }

        Ok(())
    }

    /// `relation` cut down to the rows of this tenant, as a derived table. `*`
    /// leaves out MATERIALIZED and ALIAS columns unless the settings add them.
    pub(super) fn rows_of(&self, relation: &str) -> String {
        format!(
            "(SELECT * FROM {relation} WHERE {} SETTINGS {COMPUTED_COLUMNS})",
            self.rows_predicate()
        )
    }

    // SAFETY: `TenantId` prints only a hyphenated UUID, so the literal cannot
    // close its quotes. `Client::scoped` filters every relation again on the server.
    pub(crate) fn rows_predicate(&self) -> String {
        format!("`{TENANT_COLUMN}` = '{}'", self.tenant)
    }
}

#[cfg(test)]
mod tests;
