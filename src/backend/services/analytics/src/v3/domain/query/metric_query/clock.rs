use serde::Deserialize;

use super::MetricQueryError;
use super::field::{FieldType, Source};
use super::filter::FilterBind;
use crate::v3::domain::query::time_window::{Bounds, Grain, Grid, Window};

#[derive(Debug, Deserialize)]
pub(super) struct TimeField {
    #[serde(default, rename = "field")]
    pub(super) declared: Option<String>,
    #[serde(default)]
    pub(super) json: Option<String>,
    #[serde(default)]
    pub(super) column: Option<String>,
    #[serde(default = "datetime_type")]
    pub(super) r#type: String,
}

fn datetime_type() -> String {
    "datetime".to_owned()
}

impl TimeField {
    pub(super) fn reads(&self) -> Option<&str> {
        self.declared.as_deref()
    }

    pub(super) fn physical_keys(&self, at: &str, into: &mut Vec<(String, &'static str)>) {
        if self.json.is_some() {
            into.push((format!("{at}.json"), "json"));
        }
        if self.column.is_some() {
            into.push((format!("{at}.column"), "column"));
        }
    }

    pub(super) fn source(&self) -> Result<Source<'_>, MetricQueryError> {
        if self.r#type != "datetime" {
            return Err(MetricQueryError::ClockType(self.r#type.clone()));
        }
        Source::resolve(self.json.as_deref(), self.column.as_deref())
            .ok_or(MetricQueryError::ClockSource)
    }
}

pub(super) fn clock_expression(
    source: Source<'_>,
    qualifier: Option<&str>,
) -> Result<String, MetricQueryError> {
    let read = source.sql(FieldType::String, qualifier)?;

    Ok(match source {
        Source::Json { .. } => format!("parseDateTimeBestEffortOrNull({read})"),
        Source::Column(_) => read,
    })
}

pub(super) fn bucket_expression(grain: Grain, clock: &str) -> String {
    // WORKAROUND: ClickHouse refuses a timezone argument on a `Date` clock, so
    // every clock is read as a UTC `DateTime` before it is bucketed.
    let instant = format!("toDateTime({clock}, 'UTC')");

    match grain {
        Grain::Hour => format!("toStartOfHour({instant}, 'UTC')"),
        Grain::Day => format!("toStartOfDay({instant}, 'UTC')"),
        Grain::Week => format!("toStartOfWeek({instant}, 1, 'UTC')"),
        Grain::Month => format!("toStartOfMonth({instant}, 'UTC')"),
    }
}

pub(super) fn fill_clause(grid: Grid, binds: &mut Vec<FilterBind>) -> String {
    let unit = match grid.grain {
        Grain::Hour => "HOUR",
        Grain::Day => "DAY",
        Grain::Week => "WEEK",
        Grain::Month => "MONTH",
    };
    let step = format!("INTERVAL 1 {unit}");

    // INVARIANT: `TO` is exclusive, so it is one step after the bucket of the last millisecond.
    let bucketed = bucket_expression(grid.grain, "fromUnixTimestamp64Milli(?, 'UTC')");
    binds.push(FilterBind::Int(grid.from.timestamp_millis()));
    binds.push(FilterBind::Int(
        grid.to.timestamp_millis().saturating_sub(1),
    ));

    format!(" WITH FILL FROM {bucketed} TO {bucketed} + {step} STEP {step}")
}

pub(super) fn add_window_predicates(
    window: &Window,
    time_expression: Option<&str>,
    where_parts: &mut Vec<String>,
    binds: &mut Vec<FilterBind>,
) -> Result<(), MetricQueryError> {
    let Window::Requested { bounds, .. } = window else {
        return Ok(());
    };
    let Some(clock) = time_expression else {
        return Err(MetricQueryError::ClocklessWindow);
    };

    match *bounds {
        Bounds::Finite { from, to } => {
            where_parts.push(format!("{clock} >= fromUnixTimestamp64Milli(?, 'UTC')"));
            where_parts.push(format!("{clock} < fromUnixTimestamp64Milli(?, 'UTC')"));
            binds.push(FilterBind::Int(from.timestamp_millis()));
            binds.push(FilterBind::Int(to.timestamp_millis()));
        }
        Bounds::Unbounded => where_parts.push(format!("{clock} IS NOT NULL")),
    }

    Ok(())
}
