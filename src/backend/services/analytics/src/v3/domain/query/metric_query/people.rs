use serde::Deserialize;

use super::MetricQueryError;
use super::field::is_identifier;

const LATEST_NAME_CTE: &str = "__person_name";
const EMAIL_CTE: &str = "__people_by_email";
const ID_CTE: &str = "__people_by_id";
const IDENTITY_TABLE: &str = "identity_persons";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum PersonHandle {
    Email,
    Id,
}

impl From<crate::v3::domain::kinds::dataset::declaration::PersonHandle> for PersonHandle {
    fn from(declared: crate::v3::domain::kinds::dataset::declaration::PersonHandle) -> Self {
        use crate::v3::domain::kinds::dataset::declaration::PersonHandle as Declared;

        match declared {
            Declared::Email => Self::Email,
            Declared::Id => Self::Id,
        }
    }
}

impl PersonHandle {
    pub(super) fn cte(self) -> &'static str {
        match self {
            Self::Email => EMAIL_CTE,
            Self::Id => ID_CTE,
        }
    }

    pub(super) fn key(self, read: &str) -> String {
        match self {
            Self::Email => read.to_owned(),
            Self::Id => format!("toString({read})"),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct People {
    database: String,
}

impl People {
    pub(crate) fn new(database: impl Into<String>) -> Self {
        Self {
            database: database.into(),
        }
    }

    pub(super) fn persons(&self) -> (&str, &'static str) {
        (&self.database, IDENTITY_TABLE)
    }

    pub(super) fn prelude(
        &self,
        handles: &[PersonHandle],
        tenant_rows: &str,
    ) -> Result<String, MetricQueryError> {
        if !is_identifier(&self.database) {
            return Err(MetricQueryError::Identifier(self.database.clone()));
        }
        let persons = format!("`{}`.`{IDENTITY_TABLE}`", self.database);

        let mut ctes = vec![format!(
            "{LATEST_NAME_CTE} AS (SELECT `person_id`, argMax(`value_effective`, (`created_at`, `value_effective`)) AS `display_name` FROM {persons} WHERE {tenant_rows} AND `value_type` = 'display_name' GROUP BY `person_id`)"
        )];
        for handle in handles {
            ctes.push(match handle {
                PersonHandle::Email => format!(
                    "{EMAIL_CTE} AS (SELECT `h`.`handle` AS `handle`, toString(`h`.`person_id`) AS `person_id`, `n`.`display_name` AS `display_name` FROM (SELECT `value_effective` AS `handle`, argMax(`person_id`, (`created_at`, `person_id`)) AS `person_id` FROM {persons} WHERE {tenant_rows} AND `value_type` = 'email' GROUP BY `value_effective`) AS `h` LEFT JOIN {LATEST_NAME_CTE} AS `n` ON `n`.`person_id` = `h`.`person_id`)"
                ),
                PersonHandle::Id => format!(
                    "{ID_CTE} AS (SELECT toString(`i`.`person_id`) AS `handle`, toString(`i`.`person_id`) AS `person_id`, `n`.`display_name` AS `display_name` FROM (SELECT DISTINCT `person_id` FROM {persons} WHERE {tenant_rows}) AS `i` LEFT JOIN {LATEST_NAME_CTE} AS `n` ON `n`.`person_id` = `i`.`person_id`)"
                ),
            });
        }

        Ok(format!("WITH {} ", ctes.join(", ")))
    }
}
