use std::collections::HashSet;
use std::fmt;

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::v3::domain::definition::{DefinitionId, DefinitionStoreError};
use crate::v3::domain::kinds::dataset::declaration::Declaration;
use crate::v3::domain::kinds::metric::answerable;
use crate::v3::domain::query::metric_query::{
    Agg, ColumnKind, FieldLabel, FieldType, MetricQuery, Output, RECORD_REF_COLUMN,
    RECORD_TIME_COLUMN, is_identifier,
};

pub(crate) mod values;

const RESERVED_PREFIX: &str = "__";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PersonalSettings {
    /// The `as_name` of the field that names the person.
    pub(crate) person_field: String,
    /// The `as_name` of the aggregated numeric field read as the value.
    pub(crate) value_field: String,
    /// A label for the value such as `lines`, or null for none.
    pub(crate) unit: Option<String>,
    /// How the value is written: `number`, `percent`, `duration` or `currency`.
    pub(crate) format: MetricFormat,
    /// Which way is better: `higher_is_better`, `lower_is_better` or `neutral`.
    pub(crate) direction: Direction,
    /// What the value means, in words people read.
    pub(crate) description: String,
    /// The columns of the records dialog, in this order. Leave it out to show
    /// the time and the fields of the metric.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) record_columns: Option<Vec<RecordColumn>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(try_from = "RecordColumnEntry", into = "RecordColumnEntry")]
pub(crate) struct RecordColumn {
    pub(crate) key: String,
    pub(crate) source: RecordSource,
    pub(crate) r#type: FieldType,
    pub(crate) label: FieldLabel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordSource {
    Column(String),
    Field(String),
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RecordColumnEntry {
    /// The key of the column in the records dialog: letters, digits or underscore.
    key: String,
    /// The table column to show, when the metric reads a table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    column: Option<String>,
    /// The dataset field to show, when the metric reads a dataset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    field: Option<String>,
    /// How the value is read: `string`, `int` or `float`.
    r#type: FieldType,
    /// The title of the column in the records dialog.
    #[schemars(with = "String")]
    label: FieldLabel,
}

impl TryFrom<RecordColumnEntry> for RecordColumn {
    type Error = SettingsError;

    fn try_from(entry: RecordColumnEntry) -> Result<Self, Self::Error> {
        let source = match (entry.column, entry.field) {
            (Some(column), None) => RecordSource::Column(column),
            (None, Some(field)) => RecordSource::Field(field),
            (None, None) => return Err(SettingsError::NoRecordSource(entry.key)),
            (Some(_), Some(_)) => return Err(SettingsError::TwoRecordSources(entry.key)),
        };

        Ok(Self {
            key: entry.key,
            source,
            r#type: entry.r#type,
            label: entry.label,
        })
    }
}

impl From<RecordColumn> for RecordColumnEntry {
    fn from(record: RecordColumn) -> Self {
        let (column, field) = match record.source {
            RecordSource::Column(column) => (Some(column), None),
            RecordSource::Field(field) => (None, Some(field)),
        };

        Self {
            key: record.key,
            column,
            field,
            r#type: record.r#type,
            label: record.label,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MetricFormat {
    Number,
    Percent,
    Duration,
    Currency,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Direction {
    HigherIsBetter,
    LowerIsBetter,
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Calculation {
    Sum,
    Count,
    CountDistinct,
    Avg,
    Min,
    Max,
    Percentile,
    Ratio,
    Percent,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum SettingsError {
    #[error(
        "the personal settings name person field `{0}`, which is not one of this metric's as_name values"
    )]
    NoPersonField(String),
    #[error(
        "the personal settings name person field `{0}`, which carries no person handle: \
         set `person` on it, or read a dataset field declared with `person`"
    )]
    NoPersonHandle(String),
    #[error(
        "the personal settings name person field `{0}`, which carries an aggregate, \
         so it names no one person"
    )]
    AggregatedPerson(String),
    #[error(
        "the personal settings name value field `{0}`, which is not one of this metric's as_name values"
    )]
    NoValueField(String),
    #[error(
        "the personal settings name value field `{0}`, which carries no `agg` or `divide`, \
         so it gives no one value per person"
    )]
    NotAggregated(String),
    #[error("the personal settings name value field `{0}`, which is not a number")]
    NotANumber(String),
    #[error(
        "the personal settings name value field `{0}`, which reads `agg: last`; a personal \
         value reads a count, a sum, an average, a minimum, a maximum, a percentile or a divide"
    )]
    LastValue(String),
    #[error(
        "the personal settings name value field `{0}`, which divides a field \
         that carries no `agg`, so it gives no one value per person"
    )]
    UnaggregatedRatio(String),
    #[error(
        "`{0}` starts with `__`, which this service keeps for the names it writes itself; \
         give that field another `as_name`"
    )]
    ReservedName(String),
    #[error(
        "`{RECORD_TIME_COLUMN}` names the time of each personal record; \
         give that field another `as_name`"
    )]
    RecordTime,
    #[error(
        "record column `{0}` names no `column` and no `field`: give one `column` \
         of the metric's table or one `field` of its dataset"
    )]
    NoRecordSource(String),
    #[error(
        "record column `{0}` names a `column` and a `field`: give only the `column` \
         of the metric's table or only the `field` of its dataset"
    )]
    TwoRecordSources(String),
    #[error(
        "`record_columns[{0}]` names a dataset `field`, but this metric reads a table: \
         name a `column` of that table"
    )]
    RecordColumnSource(usize),
    #[error(
        "`record_columns[{0}]` names a table `column`, but this metric reads a dataset: \
         name a `field` of that dataset"
    )]
    RecordFieldSource(usize),
    #[error("`{0}` is not a field of the dataset this metric reads")]
    UnknownRecordField(String),
    #[error("record column `{0}` must be 1-128 characters of letters, digits or underscore")]
    RecordName(String),
    #[error(
        "record column `{0}` starts with `__`, which this service keeps for the names it \
         writes itself; give that record column another `key`"
    )]
    ReservedRecordKey(String),
    #[error(
        "`{RECORD_TIME_COLUMN}` names the date of each personal record; \
         give that record column another `key`"
    )]
    RecordTimeKey,
    #[error(
        "`{RECORD_REF_COLUMN}` names the reference of each personal record; \
         give that record column another `key`"
    )]
    RecordRefKey,
    #[error("`record_columns` names the key `{0}` twice")]
    RepeatedRecordKey(String),
    #[error(
        "the metric has no time source, so a period cannot be read from it: \
         give the metric a `time`, or read a dataset with a default clock"
    )]
    Clockless,
    #[error("{0}")]
    TimeSource(String),
}

impl PersonalSettings {
    pub(crate) fn listed_columns(&self) -> Option<&[RecordColumn]> {
        self.record_columns.as_deref()
    }

    pub(crate) fn check_timed(
        &self,
        query: &MetricQuery,
        declaration: Option<&Declaration>,
    ) -> Result<Calculation, SettingsError> {
        let calculation = self.check(query, declaration)?;

        let timed = match declaration {
            Some(declaration) => answerable::effective_clock(query, declaration).is_some(),
            None => query
                .has_clock()
                .map_err(|error| SettingsError::TimeSource(error.to_string()))?,
        };
        if !timed {
            return Err(SettingsError::Clockless);
        }

        Ok(calculation)
    }

    pub(crate) fn check(
        &self,
        query: &MetricQuery,
        declaration: Option<&Declaration>,
    ) -> Result<Calculation, SettingsError> {
        if let Some(kept) = query
            .output_names()
            .into_iter()
            .find(|name| name.starts_with(RESERVED_PREFIX))
        {
            return Err(SettingsError::ReservedName(kept.to_owned()));
        }
        if query.record_names().any(|name| name == RECORD_TIME_COLUMN) {
            return Err(SettingsError::RecordTime);
        }

        let person = query
            .output(&self.person_field, declaration)
            .ok_or_else(|| SettingsError::NoPersonField(self.person_field.clone()))?;
        if !person.carries_a_person() {
            return Err(SettingsError::NoPersonHandle(self.person_field.clone()));
        }
        if person.agg().is_some() || person.divides() {
            return Err(SettingsError::AggregatedPerson(self.person_field.clone()));
        }

        let value = query
            .output(&self.value_field, declaration)
            .ok_or_else(|| SettingsError::NoValueField(self.value_field.clone()))?;
        if value.agg() == Some(Agg::Last) {
            return Err(SettingsError::LastValue(self.value_field.clone()));
        }
        let calculation = calculation(value)
            .ok_or_else(|| SettingsError::NotAggregated(self.value_field.clone()))?;
        if value.divides() && !query.aggregates(&self.value_field) {
            return Err(SettingsError::UnaggregatedRatio(self.value_field.clone()));
        }
        if value.kind() != ColumnKind::Number {
            return Err(SettingsError::NotANumber(self.value_field.clone()));
        }
        self.check_record_columns(query, declaration)?;

        Ok(calculation)
    }

    fn check_record_columns(
        &self,
        query: &MetricQuery,
        declaration: Option<&Declaration>,
    ) -> Result<(), SettingsError> {
        let listed = self.listed_columns().unwrap_or_default();
        let mut keys = HashSet::with_capacity(listed.len());

        for (at, record) in listed.iter().enumerate() {
            record.check_source(at, query.dataset().is_some(), declaration)?;
            record.check_key()?;
            if !keys.insert(record.key.as_str()) {
                return Err(SettingsError::RepeatedRecordKey(record.key.clone()));
            }
        }

        Ok(())
    }
}

impl RecordColumn {
    fn check_source(
        &self,
        at: usize,
        over_a_dataset: bool,
        declaration: Option<&Declaration>,
    ) -> Result<(), SettingsError> {
        match (over_a_dataset, &self.source) {
            (false, RecordSource::Column(column)) => {
                if !is_identifier(column) {
                    return Err(SettingsError::RecordName(column.clone()));
                }

                Ok(())
            }
            (true, RecordSource::Field(field)) => {
                if declaration.is_some_and(|declaration| declaration.field(field).is_none()) {
                    return Err(SettingsError::UnknownRecordField(field.clone()));
                }

                Ok(())
            }
            (false, RecordSource::Field(_)) => Err(SettingsError::RecordColumnSource(at)),
            (true, RecordSource::Column(_)) => Err(SettingsError::RecordFieldSource(at)),
        }
    }

    fn check_key(&self) -> Result<(), SettingsError> {
        let key = self.key.as_str();
        if key.starts_with(RESERVED_PREFIX) {
            return Err(SettingsError::ReservedRecordKey(key.to_owned()));
        }
        if !is_identifier(key) {
            return Err(SettingsError::RecordName(key.to_owned()));
        }
        if key == RECORD_TIME_COLUMN {
            return Err(SettingsError::RecordTimeKey);
        }
        if key == RECORD_REF_COLUMN {
            return Err(SettingsError::RecordRefKey);
        }

        Ok(())
    }
}

fn calculation(output: Output<'_>) -> Option<Calculation> {
    if output.divides() {
        return Some(if output.percent() {
            Calculation::Percent
        } else {
            Calculation::Ratio
        });
    }

    output.agg().and_then(|agg| match agg {
        Agg::Count => Some(Calculation::Count),
        Agg::CountDistinct => Some(Calculation::CountDistinct),
        Agg::Sum => Some(Calculation::Sum),
        Agg::Avg => Some(Calculation::Avg),
        Agg::Min => Some(Calculation::Min),
        Agg::Max => Some(Calculation::Max),
        Agg::Percentile(_) => Some(Calculation::Percentile),
        Agg::Last => None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PersonalMetric {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) settings: PersonalSettings,
    pub(crate) body: serde_json::Value,
}

#[async_trait]
pub(crate) trait PersonalSettingsStore: Send + Sync + fmt::Debug {
    async fn set_personal(
        &self,
        metric: &DefinitionId,
        settings: Option<&PersonalSettings>,
    ) -> Result<bool, DefinitionStoreError>;

    async fn personal_of(
        &self,
        metric: &DefinitionId,
    ) -> Result<Option<PersonalSettings>, DefinitionStoreError>;

    async fn personal_metrics(&self) -> Result<Vec<PersonalMetric>, DefinitionStoreError>;
}

#[cfg(test)]
mod tests;
