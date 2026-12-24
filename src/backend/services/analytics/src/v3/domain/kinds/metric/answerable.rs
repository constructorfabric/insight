use serde::Serialize;

use crate::v3::domain::kinds::dataset::declaration::{BUCKET_COLUMN, Declaration, FieldType};
use crate::v3::domain::query::metric_query::{Aggregate, MetricQuery, Reference, Used};
use crate::v3::domain::violation::{Reason, Violation};

pub(crate) fn check(metric: &MetricQuery, declaration: &Declaration) -> Vec<Violation> {
    let mut violations = Vec::new();

    for reference in metric.field_references() {
        check_reference(&reference, declaration, &mut violations);
    }

    let produced = metric.output_names();
    for (at, named) in metric.output_references() {
        if named != BUCKET_COLUMN && !produced.contains(&named) {
            violations.push(Violation::new(
                at,
                Reason::Unknown,
                format!(
                    "`{named}` is not a column this metric produces; it produces {}",
                    listed(&produced)
                ),
            ));
        }
    }

    violations
}

pub(crate) fn effective_clock<'a>(
    metric: &'a MetricQuery,
    declaration: &'a Declaration,
) -> Option<(&'a str, ClockSource)> {
    if let Some(named) = metric.own_clock() {
        return Some((named, ClockSource::Metric));
    }

    declaration
        .default_clock()
        .map(|field| (field.name.as_str(), ClockSource::Dataset))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ClockSource {
    Metric,
    Dataset,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct EffectiveClock {
    pub(crate) field: String,
    pub(crate) from: ClockSource,
}

impl EffectiveClock {
    pub(crate) fn of(metric: &MetricQuery, declaration: &Declaration) -> Option<Self> {
        effective_clock(metric, declaration).map(|(field, from)| Self {
            field: field.to_owned(),
            from,
        })
    }

    pub(crate) fn of_table(metric: &MetricQuery) -> Option<Self> {
        metric.table_clock().map(|field| Self {
            field: field.to_owned(),
            from: ClockSource::Metric,
        })
    }
}

fn check_reference(
    reference: &Reference<'_>,
    declaration: &Declaration,
    into: &mut Vec<Violation>,
) {
    let Some(declared) = declaration.field(reference.field) else {
        into.push(Violation::new(
            reference.at.clone(),
            Reason::Unknown,
            format!(
                "`{}` is not a field of this dataset; it declares {}",
                reference.field,
                listed(&declaration.field_names())
            ),
        ));
        return;
    };

    match &reference.used {
        Used::Selected(Some(Aggregate::Arithmetic)) if !declared.r#type.is_numeric() => {
            into.push(Violation::new(
                reference.at.clone(),
                Reason::NotAdmissible,
                format!(
                    "`{}` is declared {} and only a number can be summed, averaged or read as a percentile",
                    reference.field,
                    declared.r#type.as_str()
                ),
            ));
        }
        Used::Clock if declared.r#type != FieldType::Datetime => {
            into.push(Violation::new(
                reference.at.clone(),
                Reason::NotAdmissible,
                format!(
                    "`{}` is declared {} and a window selects by a datetime",
                    reference.field,
                    declared.r#type.as_str()
                ),
            ));
        }
        Used::Compared(value)
            if value.is_array()
                && matches!(declared.r#type, FieldType::Datetime | FieldType::Bool) =>
        {
            into.push(Violation::new(
                reference.at.clone(),
                Reason::NotAdmissible,
                format!(
                    "`{}` is declared {} and `in` compares a string, an int or a float",
                    reference.field,
                    declared.r#type.as_str()
                ),
            ));
        }
        Used::Compared(value) if !holds(declared.r#type, value) => {
            into.push(Violation::new(
                reference.at.clone(),
                Reason::Malformed,
                format!(
                    "`{}` is declared {} and the value compared against it is not one",
                    reference.field,
                    declared.r#type.as_str()
                ),
            ));
        }
        Used::Selected(_) | Used::Clock | Used::Compared(_) => {}
    }
}

fn holds(declared: FieldType, value: &serde_json::Value) -> bool {
    if let Some(listed) = value.as_array() {
        return !listed.is_empty() && listed.iter().all(|one| holds(declared, one));
    }

    match declared {
        FieldType::String | FieldType::Datetime => value.is_string(),
        FieldType::Int => value.is_i64() || value.is_u64(),
        FieldType::Float => value.is_number(),
        FieldType::Bool => value.is_boolean(),
    }
}

fn listed(names: &[&str]) -> String {
    if names.is_empty() {
        return "none".to_owned();
    }

    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests;
