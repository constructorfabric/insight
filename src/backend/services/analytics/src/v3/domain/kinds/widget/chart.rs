use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::WidgetError;
use crate::v3::domain::kinds::dataset::declaration::BUCKET_COLUMN;
use crate::v3::domain::query::metric_query::{ColumnKind, FieldLabel};

const FEWEST_VALUES: usize = 2;
// INVARIANT: the FrontX palette holds 8 colours, and a ninth series takes the colour of the first.
const MOST_VALUES: usize = 8;
const PREVIOUS_SERIES: &str = "Previous period";

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum Values {
    One(String),
    Several(Vec<String>),
}

impl Values {
    pub(super) fn columns(&self) -> Vec<&str> {
        match self {
            Self::One(column) => vec![column.as_str()],
            Self::Several(columns) => columns.iter().map(String::as_str).collect(),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct SeriesNames {
    values: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous: Option<&'static str>,
}

#[derive(Debug)]
pub(super) struct Chart<'w> {
    pub(super) x: &'w str,
    pub(super) y: &'w Values,
    pub(super) series: Option<&'w str>,
    pub(super) compare: bool,
}

impl Chart<'_> {
    pub(super) fn check_shape(&self) -> Result<(), WidgetError> {
        if let Values::Several(columns) = self.y {
            if self.series.is_some() {
                return Err(WidgetError::ValuesWithSeries);
            }
            check_values(columns)?;
        }

        if !self.compare {
            return Ok(());
        }
        if self.x != BUCKET_COLUMN {
            return Err(WidgetError::CompareNotByBucket(self.x.to_owned()));
        }
        if self.series.is_some() || matches!(self.y, Values::Several(_)) {
            return Err(WidgetError::CompareSplit);
        }

        Ok(())
    }

    pub(super) fn names(&self, labels: &BTreeMap<String, FieldLabel>) -> Option<SeriesNames> {
        if self.series.is_some() {
            return None;
        }

        Some(SeriesNames {
            values: self
                .y
                .columns()
                .into_iter()
                .map(|column| shown_name(column, labels))
                .collect(),
            previous: self.compare.then_some(PREVIOUS_SERIES),
        })
    }

    pub(super) fn check_names(
        &self,
        labels: &BTreeMap<String, FieldLabel>,
    ) -> Result<(), WidgetError> {
        let Some(shown) = self.names(labels) else {
            return Ok(());
        };
        let names: Vec<&str> = shown
            .values
            .iter()
            .map(String::as_str)
            .chain(shown.previous)
            .collect();

        for (index, name) in names.iter().enumerate() {
            if names[..index].contains(name) {
                return Err(WidgetError::RepeatedSeriesName((*name).to_owned()));
            }
        }

        Ok(())
    }

    pub(super) fn check_kinds(
        &self,
        kinds: &[(String, ColumnKind)],
        metric: &str,
    ) -> Result<(), WidgetError> {
        let Values::Several(columns) = self.y else {
            return Ok(());
        };

        for column in columns {
            let number = kinds
                .iter()
                .any(|(name, kind)| name == column && *kind == ColumnKind::Number);
            if !number {
                return Err(WidgetError::NotANumber {
                    column: column.clone(),
                    metric: metric.to_owned(),
                });
            }
        }

        Ok(())
    }
}

fn shown_name(column: &str, labels: &BTreeMap<String, FieldLabel>) -> String {
    if let Some(label) = labels.get(column) {
        return label.as_str().to_owned();
    }

    let spaced = column
        .split('_')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut letters = spaced.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => column.to_owned(),
    }
}

fn check_values(columns: &[String]) -> Result<(), WidgetError> {
    if !(FEWEST_VALUES..=MOST_VALUES).contains(&columns.len()) {
        return Err(WidgetError::ValueCount(columns.len()));
    }

    for (index, column) in columns.iter().enumerate() {
        if columns[..index].contains(column) {
            return Err(WidgetError::RepeatedValue(column.clone()));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests;
