use std::collections::HashSet;
use std::fmt::Write as _;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::MetricQueryError;
use super::agg::{Agg, aggregation};
use super::filter::{Filter, FilterBind};
use super::label::FieldLabel;
use super::money::{Money, whole_units};
use super::over::Over;
use super::people::PersonHandle;
use crate::v3::domain::kinds::dataset::declaration::FieldType as DeclaredType;
use crate::v3::domain::personal::{RecordColumn, RecordSource};

pub(super) const MAX_IDENTIFIER_CHARS: usize = 128;

#[derive(Debug, Deserialize)]
pub(crate) struct OrderBy {
    pub(crate) field: String,
    #[serde(default)]
    pub(crate) direction: Direction,
}

impl OrderBy {
    pub(crate) fn descending(&self) -> bool {
        matches!(self.direction, Direction::Desc)
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Direction {
    #[default]
    Asc,
    Desc,
}

impl Direction {
    pub(super) fn sql(self) -> &'static str {
        match self {
            Self::Asc => "ASC",
            Self::Desc => "DESC",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Unit {
    #[serde(rename = "ms")]
    Milliseconds,
    #[serde(rename = "s")]
    Seconds,
    #[serde(rename = "min")]
    Minutes,
    #[serde(rename = "h")]
    Hours,
    #[serde(rename = "d")]
    Days,
}

impl Unit {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Milliseconds => "ms",
            Self::Seconds => "s",
            Self::Minutes => "min",
            Self::Hours => "h",
            Self::Days => "d",
        }
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct Field {
    #[serde(default, rename = "field")]
    pub(super) declared: Option<String>,
    #[serde(default)]
    pub(super) json: Option<String>,
    #[serde(default)]
    pub(super) column: Option<String>,
    pub(super) r#type: FieldType,
    #[serde(flatten, deserialize_with = "aggregation")]
    pub(super) agg: Option<Agg>,
    pub(super) as_name: String,
    #[serde(default)]
    pub(super) person: Option<PersonHandle>,
    #[serde(default)]
    pub(super) when: Vec<Filter>,
    #[serde(default, rename = "where")]
    pub(super) r#where: Option<Filter>,
    #[serde(default)]
    pub(super) divide: Option<Vec<String>>,
    #[serde(default)]
    pub(super) percent: bool,
    #[serde(default)]
    pub(super) exact: bool,
    #[serde(default)]
    pub(super) unit: Option<Unit>,
    #[serde(default)]
    pub(super) label: Option<FieldLabel>,
    #[serde(default)]
    pub(super) money: Option<Money>,
    #[serde(default = "zero_fill")]
    pub(super) zero_fill: bool,
}

fn zero_fill() -> bool {
    true
}

impl From<&RecordColumn> for Field {
    fn from(record: &RecordColumn) -> Self {
        let (column, declared) = match &record.source {
            RecordSource::Column(column) => (Some(column.clone()), None),
            RecordSource::Field(field) => (None, Some(field.clone())),
        };

        Self {
            declared,
            json: None,
            column,
            r#type: record.r#type,
            agg: None,
            as_name: record.key.clone(),
            person: None,
            when: Vec::new(),
            r#where: None,
            divide: None,
            percent: false,
            exact: false,
            unit: None,
            label: Some(record.label.clone()),
            money: None,
            zero_fill: zero_fill(),
        }
    }
}

impl Field {
    pub(super) fn measures(&self) -> bool {
        self.agg.is_some() || self.divide.is_some()
    }

    pub(super) fn reads(&self) -> Option<&str> {
        self.declared.as_deref()
    }

    pub(super) fn aggregate(&self) -> Option<super::Aggregate> {
        self.agg.map(|agg| {
            if agg.arithmetic() {
                super::Aggregate::Arithmetic
            } else {
                super::Aggregate::AnyType
            }
        })
    }

    pub(super) fn result_type(&self) -> FieldType {
        self.result_type_reading(self.r#type)
    }

    pub(super) fn result_type_over(&self, over: Over<'_>) -> FieldType {
        self.result_type_reading(self.read_type(Some(over)))
    }

    pub(super) fn read_type(&self, over: Option<Over<'_>>) -> FieldType {
        let declared = over
            .zip(self.reads())
            .and_then(|(over, named)| over.declaration.field(named))
            .map(|declared| declared.r#type);

        match declared {
            Some(DeclaredType::Int) => FieldType::Int,
            Some(DeclaredType::Float) => FieldType::Float,
            Some(DeclaredType::String | DeclaredType::Datetime | DeclaredType::Bool) => {
                FieldType::String
            }
            None => self.r#type,
        }
    }

    fn result_type_reading(&self, read: FieldType) -> FieldType {
        if self.divide.is_some() {
            return FieldType::Float;
        }

        let result = match (self.agg, read) {
            (Some(Agg::Count | Agg::CountDistinct), _)
            | (Some(Agg::Sum), FieldType::Int | FieldType::String) => FieldType::Int,

            (Some(Agg::Avg | Agg::Percentile(_)), _) | (Some(Agg::Sum), FieldType::Float) => {
                FieldType::Float
            }

            (Some(Agg::Min | Agg::Max | Agg::Last) | None, declared) => declared,
        };
        self.shown_type(result)
    }

    pub(super) fn shown_type(&self, read: FieldType) -> FieldType {
        if self.in_cents() && read != FieldType::String {
            FieldType::Float
        } else {
            read
        }
    }

    pub(super) fn in_whole_units(&self, expression: String) -> String {
        if self.in_cents() {
            whole_units(&expression)
        } else {
            expression
        }
    }

    fn in_cents(&self) -> bool {
        self.money.as_ref().is_some_and(Money::cents)
    }

    pub(super) fn conditions(&self) -> &[Filter] {
        &self.when
    }

    pub(super) fn physical_keys(&self, at: &str, into: &mut Vec<(String, &'static str)>) {
        if self.json.is_some() {
            into.push((format!("{at}.json"), "json"));
        }
        if self.column.is_some() {
            into.push((format!("{at}.column"), "column"));
        }
        if self.person.is_some() {
            into.push((format!("{at}.person"), "person"));
        }
        if self.r#where.is_some() {
            into.push((format!("{at}.where"), "where"));
        }
    }

    pub(super) fn source(&self) -> Result<Source<'_>, MetricQueryError> {
        Source::resolve(self.json.as_deref(), self.column.as_deref())
            .ok_or_else(|| MetricQueryError::FieldSource(format!("field `{}`", self.as_name)))
    }

    pub(super) fn expression(
        &self,
        over: Option<Over<'_>>,
        qualifier: Option<&str>,
        clock: Option<&str>,
        binds: &mut Vec<FilterBind>,
    ) -> Result<String, MetricQueryError> {
        if self.agg == Some(Agg::Count) && self.reads_nothing() {
            return Ok(match self.condition(over, qualifier, binds)? {
                Some(condition) => format!("countIf({condition})"),
                None => "count()".to_owned(),
            });
        }

        let read = self.read(over, qualifier, binds)?;
        let condition = self.condition(over, qualifier, binds)?;

        self.aggregated_if(read, condition.as_deref(), clock)
    }

    pub(super) fn read(
        &self,
        over: Option<Over<'_>>,
        qualifier: Option<&str>,
        binds: &mut Vec<FilterBind>,
    ) -> Result<String, MetricQueryError> {
        if let Some(over) = over {
            return over.read(self.declared.as_deref(), &self.as_name, qualifier);
        }

        let source = self.source()?;

        let Some(selector) = &self.r#where else {
            return source.sql(self.r#type, qualifier);
        };

        let Source::Json { path, .. } = source else {
            return Err(MetricQueryError::Selector(self.as_name.clone()));
        };

        let selected = selector.source()?;
        let Source::Json { path: key, .. } = selected else {
            return Err(MetricQueryError::Selector(self.as_name.clone()));
        };

        let matched = selector.r#type.extract("x", key)?;
        let bound = selector.bind(selected)?;
        let compared = selector.compare(&matched, "?");
        binds.push(bound);

        // ClickHouse refuses `Array(String)` inside a `Nullable`, and an
        // ingested JSON column may be declared `Nullable(String)`.
        let element = format!(
            "arrayFirst(x -> {compared}, JSONExtractArrayRaw(ifNull({}, '')))",
            source.payload_sql(qualifier)?
        );

        self.r#type.extract(&element, path)
    }

    pub(super) fn condition(
        &self,
        over: Option<Over<'_>>,
        qualifier: Option<&str>,
        binds: &mut Vec<FilterBind>,
    ) -> Result<Option<String>, MetricQueryError> {
        if self.when.is_empty() {
            return Ok(None);
        }

        let mut parts = Vec::with_capacity(self.when.len());
        for one in &self.when {
            let (condition, bound) = one.predicate(over, qualifier)?;
            parts.push(condition);
            binds.push(bound);
        }

        Ok(Some(parts.join(" AND ")))
    }

    pub(super) fn reads_nothing(&self) -> bool {
        self.declared.is_none() && self.json.is_none() && self.column.is_none()
    }

    /// The two are this query's own `as_name`s, already selected: `ClickHouse`
    /// resolves an alias inside the same select list, so a rate needs no
    /// second pass over the table.
    pub(super) fn ratio(
        &self,
        selected: &HashSet<&str>,
    ) -> Result<Option<String>, MetricQueryError> {
        let Some((numerator, denominator)) = self.divided()? else {
            return Ok(None);
        };

        for name in [numerator, denominator] {
            if !selected.contains(name) {
                return Err(self.divides_no_earlier(name));
            }
        }

        Ok(Some(ratio_sql(numerator, denominator, self.percent)))
    }

    pub(super) fn divided(&self) -> Result<Option<(&str, &str)>, MetricQueryError> {
        let Some(names) = &self.divide else {
            return Ok(None);
        };

        let [numerator, denominator] = names.as_slice() else {
            return Err(MetricQueryError::Ratio(format!(
                "`{}` divides exactly two of this query's fields",
                self.as_name
            )));
        };

        Ok(Some((numerator, denominator)))
    }

    pub(super) fn divides_no_earlier(&self, name: &str) -> MetricQueryError {
        MetricQueryError::Ratio(format!(
            "`{}` divides `{name}`, which no earlier field of this query selects",
            self.as_name
        ))
    }

    pub(super) fn aggregated_if(
        &self,
        read: String,
        condition: Option<&str>,
        clock: Option<&str>,
    ) -> Result<String, MetricQueryError> {
        let Some(agg) = self.agg else {
            return Ok(read);
        };

        agg.call(&read, condition, clock)
            .ok_or_else(|| MetricQueryError::LastWithoutClock(self.as_name.clone()))
    }

    pub(super) fn zero_when_empty(&self) -> bool {
        self.zero_fill && self.divide.is_none() && self.agg.is_some_and(Agg::zero_without_rows)
    }
}

pub(crate) fn ratio_sql(numerator: &str, denominator: &str, percent: bool) -> String {
    let division = format!("(`{numerator}` / nullIf(`{denominator}`, 0))");

    if percent {
        format!("(100 * {division})")
    } else {
        division
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Source<'a> {
    Json {
        payload: Option<&'a str>,
        path: &'a str,
    },
    Column(&'a str),
}

impl<'a> Source<'a> {
    pub(super) fn resolve(json: Option<&'a str>, column: Option<&'a str>) -> Option<Self> {
        match (json, column) {
            (Some(path), payload) => Some(Self::Json { payload, path }),
            (None, Some(column)) => Some(Self::Column(column)),
            (None, None) => None,
        }
    }

    pub(super) fn name(self) -> &'a str {
        match self {
            Self::Json { path: name, .. } | Self::Column(name) => name,
        }
    }

    pub(super) fn payload_sql(self, qualifier: Option<&str>) -> Result<String, MetricQueryError> {
        let Self::Json { payload, .. } = self else {
            return Err(MetricQueryError::Identifier(self.name().to_owned()));
        };

        Ok(match payload {
            Some(column) => qualified(column, qualifier)?,
            None => match qualifier {
                Some(alias) => format!("`{alias}`.raw_data"),
                None => "raw_data".to_owned(),
            },
        })
    }

    pub(super) fn sql(
        self,
        field_type: FieldType,
        qualifier: Option<&str>,
    ) -> Result<String, MetricQueryError> {
        match self {
            Self::Json { path, .. } => {
                let payload = self.payload_sql(qualifier)?;
                field_type.extract(&payload, path)
            }
            Self::Column(column) => qualified(column, qualifier),
        }
    }
}

fn qualified(column: &str, qualifier: Option<&str>) -> Result<String, MetricQueryError> {
    if !is_identifier(column) {
        return Err(MetricQueryError::Identifier(column.to_owned()));
    }

    Ok(match qualifier {
        Some(alias) => format!("`{alias}`.`{column}`"),
        None => format!("`{column}`"),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum FieldType {
    String,
    Int,
    Float,
}

impl FieldType {
    pub(super) fn extract(self, payload: &str, path: &str) -> Result<String, MetricQueryError> {
        let function = match self {
            Self::String => "JSONExtractString",
            Self::Int => "JSONExtractInt",
            Self::Float => "JSONExtractFloat",
        };

        let mut keys = String::new();
        for segment in path.split('.') {
            if segment.is_empty() || segment.chars().count() > MAX_IDENTIFIER_CHARS {
                return Err(MetricQueryError::JsonKey(path.to_owned()));
            }
            let _ = write!(keys, ", {}", json_key_literal(segment));
        }

        Ok(format!("{function}({payload}{keys})"))
    }
}

pub(crate) fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_IDENTIFIER_CHARS
        && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `?` doubles because the driver binds by scanning the raw query text with
/// no regard for quoting, so a single `?` here would take a bound parameter
/// and shift every later one.
fn json_key_literal(key: &str) -> String {
    format!(
        "'{}'",
        key.replace('\\', r"\\")
            .replace('\'', r"\'")
            .replace('?', "??")
    )
}

/// `ClickHouse`'s `JSON` format serialises wide integers as JSON strings;
/// parse the columns typed `int`/`float` back into numbers.
pub(super) fn coerce_value(value: serde_json::Value, field_type: FieldType) -> serde_json::Value {
    let serde_json::Value::String(text) = value else {
        return value;
    };

    match field_type {
        FieldType::String => {}
        FieldType::Int => {
            if let Ok(number) = text.parse::<i64>() {
                return serde_json::Value::Number(number.into());
            }
            if let Ok(number) = text.parse::<u64>() {
                return serde_json::Value::Number(number.into());
            }
        }
        FieldType::Float => {
            if let Some(number) = text
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
            {
                return serde_json::Value::Number(number);
            }
        }
    }

    serde_json::Value::String(text)
}
