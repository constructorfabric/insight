use std::collections::HashMap;

use serde_json::{Number, Value};

use crate::v3::domain::access::{Caller, Grantee, PersonId};
use crate::v3::domain::definition::{DefinitionId, DefinitionKind, DefinitionStoreError};
use crate::v3::domain::folders::DefinitionStore;
use crate::v3::domain::metric_run::MetricRuns;
use crate::v3::domain::personal::{Calculation, PersonalMetric};
use crate::v3::domain::query::metric_query::{Agg, MetricQuery, Output, RunResult};
use crate::v3::domain::query::time_window::Window;
use crate::v3::domain::sharing::{Grant, Shared};
use crate::v3::domain::surfaces::CustomError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shown {
    pub(crate) personal_metric: PersonalMetric,
    pub(crate) shared_by: Option<Grant>,
}

#[derive(Debug)]
pub(crate) struct Listed {
    pub(crate) shown: Shown,
    pub(crate) calculation: Calculation,
    pub(crate) level: Option<f64>,
}

#[derive(Debug)]
pub(crate) struct Team {
    pub(crate) id: String,
    pub(crate) persons: Vec<PersonId>,
}

#[derive(Debug)]
pub(crate) struct Asked {
    pub(crate) persons: Vec<PersonId>,
    pub(crate) teams: Vec<Team>,
    pub(crate) window: Window,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ShareError {
    #[error("personal metric `{0}` was not found")]
    Missing(String),
    #[error("personal metric `{0}` is not shared with everyone")]
    NotEveryone(String),
    #[error(transparent)]
    Store(DefinitionStoreError),
}

#[derive(Debug)]
pub(crate) struct Values {
    pub(crate) persons: Vec<(PersonId, Option<Number>)>,
    pub(crate) teams: Vec<Option<Number>>,
}

#[derive(Debug)]
pub(crate) struct PersonalMetrics<'a> {
    store: &'a dyn DefinitionStore,
    runs: MetricRuns<'a>,
    caller: Caller,
}

impl<'a> PersonalMetrics<'a> {
    pub(crate) fn new(
        store: &'a dyn DefinitionStore,
        runs: MetricRuns<'a>,
        caller: Caller,
    ) -> Self {
        Self {
            store,
            runs,
            caller,
        }
    }

    pub(crate) async fn listed(&self) -> Result<Vec<Listed>, CustomError> {
        let stored = self
            .store
            .personal_metrics()
            .await
            .map_err(CustomError::Store)?;

        let mut listed = Vec::with_capacity(stored.len());
        for held in stored {
            let Some(shown) = self.shown(held).await? else {
                continue;
            };
            match self.calculation(&shown.personal_metric).await {
                Ok((calculation, level)) => listed.push(Listed {
                    shown,
                    calculation,
                    level,
                }),
                Err(
                    error @ (CustomError::Body(_)
                    | CustomError::DatasetNotReady(_)
                    | CustomError::Personal(_)),
                ) => {
                    tracing::warn!(
                        %error,
                        metric_id = shown.personal_metric.id,
                        "a personal metric is left out of the listing: its calculation cannot be read"
                    );
                }
                Err(error) => return Err(error),
            }
        }

        Ok(listed)
    }

    /// Metrics a scoring run may read. An administrator grant does not count:
    /// the value is stored on a shared run, so the metric must be shared with everyone.
    pub(crate) async fn scoring_metrics(
        &self,
        ids: &[DefinitionId],
    ) -> Result<Vec<PersonalMetric>, ShareError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let stored: HashMap<String, PersonalMetric> = self
            .store
            .personal_metrics()
            .await
            .map_err(ShareError::Store)?
            .into_iter()
            .map(|held| (held.id.clone(), held))
            .collect();

        let mut metrics = Vec::with_capacity(ids.len());
        for id in ids {
            let Some(held) = stored.get(id.as_str()).cloned() else {
                return Err(ShareError::Missing(id.as_str().to_owned()));
            };
            let grants = self
                .store
                .grants_of(Shared::Metric(id))
                .await
                .map_err(ShareError::Store)?;
            if !grants
                .iter()
                .any(|grant| grant.grantee == Grantee::Everyone)
            {
                return Err(ShareError::NotEveryone(id.as_str().to_owned()));
            }
            metrics.push(held);
        }

        Ok(metrics)
    }

    pub(crate) async fn asked(
        &self,
        ids: &[DefinitionId],
    ) -> Result<Vec<PersonalMetric>, CustomError> {
        let stored: HashMap<String, PersonalMetric> = self
            .store
            .personal_metrics()
            .await
            .map_err(CustomError::Store)?
            .into_iter()
            .map(|held| (held.id.clone(), held))
            .collect();

        let mut asked = Vec::with_capacity(ids.len());
        for id in ids {
            let missing = || CustomError::NotFound {
                kind: DefinitionKind::Metric,
                id: id.as_str().to_owned(),
            };
            let held = stored.get(id.as_str()).cloned().ok_or_else(missing)?;
            if self.caller.is_administrator() {
                asked.push(held);
                continue;
            }
            let shown = self.shown(held).await?.ok_or_else(missing)?;
            asked.push(shown.personal_metric);
        }

        Ok(asked)
    }

    pub(crate) async fn values(
        &self,
        personal_metric: &PersonalMetric,
        asked: &Asked,
    ) -> Result<Values, CustomError> {
        let query: MetricQuery =
            serde_json::from_value(personal_metric.body.clone()).map_err(CustomError::Body)?;
        let reading = self.runs.reading(&query).await?;

        let mut persons = Vec::with_capacity(asked.persons.len());
        if !asked.persons.is_empty() {
            let result = self
                .runs
                .run_read(&reading, |people, engine, over| {
                    query.personal_values(
                        &personal_metric.settings,
                        &asked.persons,
                        &asked.window,
                        people,
                        engine,
                        over,
                    )
                })
                .await?;
            let mut found = by_person(&result);
            persons.extend(
                asked
                    .persons
                    .iter()
                    .map(|person| (*person, found.remove(person).flatten())),
            );
        }

        let mut teams = Vec::with_capacity(asked.teams.len());
        for team in &asked.teams {
            if team.persons.is_empty() {
                teams.push(None);
                continue;
            }
            let result = self
                .runs
                .run_read(&reading, |people, engine, over| {
                    query.team_value(
                        &personal_metric.settings,
                        &team.persons,
                        &asked.window,
                        people,
                        engine,
                        over,
                    )
                })
                .await?;
            teams.push(only_value(&result));
        }

        Ok(Values { persons, teams })
    }

    async fn shown(&self, personal_metric: PersonalMetric) -> Result<Option<Shown>, CustomError> {
        let Ok(id) = DefinitionId::parse(&personal_metric.id) else {
            return Ok(None);
        };
        let grants = self
            .store
            .grants_of(Shared::Metric(&id))
            .await
            .map_err(CustomError::Store)?;

        Ok(shown(self.caller, personal_metric, grants))
    }

    pub(crate) async fn calculation(
        &self,
        personal_metric: &PersonalMetric,
    ) -> Result<(Calculation, Option<f64>), CustomError> {
        let query: MetricQuery =
            serde_json::from_value(personal_metric.body.clone()).map_err(CustomError::Body)?;
        let declaration = self.runs.declaration_of(&query).await?;

        let settings = &personal_metric.settings;
        let calculation = settings
            .check_timed(&query, declaration.as_ref())
            .map_err(CustomError::Personal)?;
        let level = query
            .output(&settings.value_field, declaration.as_ref())
            .and_then(Output::agg)
            .and_then(Agg::level);

        Ok((calculation, level))
    }
}

fn shown(caller: Caller, personal_metric: PersonalMetric, grants: Vec<Grant>) -> Option<Shown> {
    if caller.is_administrator() {
        let shared_by = grants.into_iter().max_by_key(|grant| grant.created_at);
        return Some(Shown {
            personal_metric,
            shared_by,
        });
    }

    let reaching = |grantee: Grantee| grants.iter().find(|grant| grant.grantee == grantee);
    let shared_by = reaching(Grantee::Person(caller.person))
        .or_else(|| reaching(Grantee::Everyone))?
        .clone();

    Some(Shown {
        personal_metric,
        shared_by: Some(shared_by),
    })
}

fn column(result: &RunResult, name: &str) -> Option<usize> {
    result.columns.iter().position(|column| column == name)
}

fn by_person(result: &RunResult) -> HashMap<PersonId, Option<Number>> {
    let (Some(person), Some(value)) = (column(result, "person_id"), column(result, "value")) else {
        return HashMap::new();
    };

    result
        .rows
        .iter()
        .filter_map(|row| {
            let id = row.get(person)?.as_str().and_then(PersonId::parse)?;
            Some((id, row.get(value).and_then(number)))
        })
        .collect()
}

fn only_value(result: &RunResult) -> Option<Number> {
    let value = column(result, "value")?;

    result.rows.first()?.get(value).and_then(number)
}

fn number(value: &Value) -> Option<Number> {
    match value {
        Value::Number(number) => Some(number.clone()),
        Value::String(text) => text
            .parse::<i64>()
            .map(Number::from)
            .or_else(|_| text.parse::<u64>().map(Number::from))
            .ok()
            .or_else(|| text.parse::<f64>().ok().and_then(Number::from_f64)),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

#[cfg(test)]
mod tests;
