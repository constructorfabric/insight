use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use thiserror::Error;

use super::Column;
use super::order::INNER;
use crate::domain::kinds::dataset::declaration::BUCKET_COLUMN;
use crate::domain::kinds::widget::Role;
use crate::domain::query::metric_query::{ColumnKind, CompiledQuery, FieldType, FilterBind};
use crate::domain::query::time_window::{Grain, Window};

const INSTANT_FORMATS: [&str; 2] = ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"];

#[derive(Debug, Serialize)]
struct Pointed {
    role: Role,
    column: String,
    value: Value,
}

#[derive(Debug, Serialize)]
pub(crate) struct Point(Vec<Pointed>);

#[derive(Debug, Error)]
pub(crate) enum PointError {
    #[error("`{role}` is not a role this widget narrows by; it narrows by: {roles}")]
    Role { role: Role, roles: String },
    #[error("the value for `{role}` must be {expected} to match column `{column}`")]
    Value {
        role: Role,
        column: String,
        expected: String,
    },
    #[error("the {} of `{role}` is outside the range of this read", .grain.name())]
    Outside { role: Role, grain: Grain },
}

impl PointError {
    pub(crate) fn role(&self) -> Role {
        match self {
            Self::Role { role, .. } | Self::Value { role, .. } | Self::Outside { role, .. } => {
                *role
            }
        }
    }
}

#[derive(Debug)]
enum Held {
    Null,
    Text(String),
    Whole(i64),
    Number(f64),
    Instant(i64),
}

#[derive(Debug)]
pub(super) struct Equality {
    column: String,
    held: Held,
}

impl Equality {
    pub(super) fn predicate(&self, binds: &mut Vec<FilterBind>) -> String {
        let column = format!("{INNER}.`{}`", self.column);

        match &self.held {
            Held::Null => format!("isNull({column})"),
            Held::Text(text) => {
                binds.push(FilterBind::Str(text.clone()));
                format!("toString({column}) = ?")
            }
            Held::Whole(whole) => {
                binds.push(FilterBind::Int(*whole));
                format!("toInt64OrNull(toString({column})) = ?")
            }
            Held::Number(number) => {
                binds.push(FilterBind::Float(*number));
                format!("toFloat64OrNull(toString({column})) = ?")
            }
            Held::Instant(millis) => {
                binds.push(FilterBind::Int(*millis));
                format!("toDateTime64({column}, 3, 'UTC') = fromUnixTimestamp64Milli(?, 'UTC')")
            }
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Narrowing {
    pub(super) equalities: Vec<Equality>,
    pub(super) applied: BTreeMap<Role, Value>,
}

impl Point {
    pub(crate) fn resolve(
        asked: BTreeMap<Role, Value>,
        roles: &[(Role, String)],
    ) -> Result<Self, PointError> {
        asked
            .into_iter()
            .map(|(role, value)| {
                let column = roles
                    .iter()
                    .find(|(held, _)| *held == role)
                    .map(|(_, column)| column.clone())
                    .ok_or_else(|| PointError::Role {
                        role,
                        roles: named(roles),
                    })?;

                Ok(Pointed {
                    role,
                    column,
                    value,
                })
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    pub(super) fn window(&self, window: Window) -> Result<Window, PointError> {
        let Some(grain) = window.grain() else {
            return Ok(window);
        };

        self.0
            .iter()
            .filter(|pointed| pointed.column == BUCKET_COLUMN)
            .try_fold(window, |window, pointed| {
                let start = instant(&pointed.value)
                    .filter(|start| grain.starts(*start))
                    .ok_or_else(|| pointed.refused(&format!("the start of a {}", grain.name())))?;
                let outside = || PointError::Outside {
                    role: pointed.role,
                    grain,
                };
                let end = grain.end(start).ok_or_else(outside)?;

                window.within(start, end).ok_or_else(outside)
            })
    }

    pub(super) fn narrowing(
        &self,
        columns: &[Column],
        compiled: &CompiledQuery,
        window: &Window,
    ) -> Result<Narrowing, PointError> {
        let mut narrowing = Narrowing::default();
        // INVARIANT: a read with a grain injects the `bucket` column and refuses a field named `bucket`, so only then is `bucket` the window.
        let injected_bucket = window.grain().is_some();

        for pointed in &self.0 {
            let Some(column) = columns.iter().find(|column| column.key == pointed.column) else {
                continue;
            };
            if !(injected_bucket && column.key == BUCKET_COLUMN) {
                let held = pointed.held(column.kind, compiled.column_type(&column.key))?;
                narrowing.equalities.push(Equality {
                    column: column.key.clone(),
                    held,
                });
            }
            narrowing
                .applied
                .insert(pointed.role, pointed.value.clone());
        }

        Ok(narrowing)
    }
}

impl Pointed {
    fn refused(&self, expected: &str) -> PointError {
        PointError::Value {
            role: self.role,
            column: self.column.clone(),
            expected: expected.to_owned(),
        }
    }

    fn held(&self, kind: ColumnKind, declared: Option<FieldType>) -> Result<Held, PointError> {
        let value = &self.value;
        if value.is_null() {
            return Ok(Held::Null);
        }

        let (held, expected) = match kind {
            ColumnKind::Text => (text(value).map(Held::Text), "text"),
            ColumnKind::Number if declared == Some(FieldType::Int) => (
                whole(value)
                    .map(Held::Whole)
                    .or_else(|| number(value).map(Held::Number)),
                "a number",
            ),
            ColumnKind::Number => (number(value).map(Held::Number), "a number"),
            ColumnKind::Date => (
                instant(value).map(|at| Held::Instant(at.timestamp_millis())),
                "a date",
            ),
        };

        held.ok_or_else(|| self.refused(expected))
    }
}

fn named(roles: &[(Role, String)]) -> String {
    if roles.is_empty() {
        return "none".to_owned();
    }

    roles
        .iter()
        .map(|(role, _)| role.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

// INVARIANT: a text field may read a numeric or a boolean column raw, and Text compares `toString` of the column, so the warehouse's JSON number or bool matches as its text.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn whole(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|number| number.is_finite())
}

fn instant(value: &Value) -> Option<DateTime<Utc>> {
    let text = value.as_str()?;
    if let Ok(dated) = DateTime::parse_from_rfc3339(text) {
        return Some(dated.with_timezone(&Utc));
    }
    if let Some(naive) = INSTANT_FORMATS
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
    {
        return Some(naive.and_utc());
    }

    let day = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;

    Some(day.and_hms_opt(0, 0, 0)?.and_utc())
}
