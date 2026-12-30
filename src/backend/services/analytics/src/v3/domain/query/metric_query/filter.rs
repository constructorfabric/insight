use serde::ser::SerializeSeq as _;
use serde::{Deserialize, Serialize, Serializer};

use super::MetricQueryError;
use super::field::{FieldType, Source};
use super::over::Over;
use crate::v3::domain::kinds::dataset::declaration::FieldType as DeclaredType;
use crate::v3::domain::kinds::dataset::read::{Form, lenient_datetime};

const MAX_LISTED_VALUES: usize = 1000;

fn placeholder(declared: DeclaredType) -> String {
    match declared {
        DeclaredType::Datetime => lenient_datetime("?"),
        DeclaredType::String | DeclaredType::Int | DeclaredType::Float | DeclaredType::Bool => {
            "?".to_owned()
        }
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct Filter {
    #[serde(default, rename = "field")]
    pub(super) declared: Option<String>,
    #[serde(default)]
    pub(super) json: Option<String>,
    #[serde(default)]
    pub(super) column: Option<String>,
    pub(super) r#type: FieldType,
    pub(super) op: FilterOp,
    pub(super) value: serde_json::Value,
}

impl Filter {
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
        Source::resolve(self.json.as_deref(), self.column.as_deref())
            .ok_or_else(|| MetricQueryError::FieldSource("a filter".to_owned()))
    }

    pub(super) fn predicate(
        &self,
        over: Option<Over<'_>>,
        qualifier: Option<&str>,
    ) -> Result<(String, FilterBind), MetricQueryError> {
        if let Some(over) = over {
            let read = over.read_as(
                self.declared.as_deref(),
                "a filter",
                qualifier,
                Form::Recorded,
            )?;
            let declared = over.type_of(self.declared.as_deref(), "a filter")?;
            let named = self.declared.as_deref().unwrap_or("a filter");
            let bound = self.declared_bind(declared, named)?;

            return Ok((self.compare(&read, &placeholder(declared)), bound));
        }

        let source = self.source()?;
        let read = source.sql(self.r#type, qualifier)?;
        let bound = self.bind(source)?;

        Ok((self.compare(&read, "?"), bound))
    }

    pub(super) fn compare(&self, read: &str, placeholder: &str) -> String {
        let operator = match self.op {
            // INVARIANT: ClickHouse converts each listed value to the type of `read` and drops
            // a value it cannot hold exactly, so a list of one value keeps the rows of `eq`.
            FilterOp::In => "IN",
            FilterOp::Eq => "=",
            FilterOp::Ne => "!=",
            FilterOp::Gt => ">",
            FilterOp::Gte => ">=",
            FilterOp::Lt => "<",
            FilterOp::Lte => "<=",
        };

        format!("{read} {operator} {placeholder}")
    }

    fn declared_bind(
        &self,
        declared: DeclaredType,
        named: &str,
    ) -> Result<FilterBind, MetricQueryError> {
        let refused = || MetricQueryError::FilterValue(named.to_owned());
        let listed = self.op == FilterOp::In;
        let read = match declared {
            DeclaredType::String => Read::Str,
            DeclaredType::Int => Read::Int,
            DeclaredType::Float => Read::Float,
            DeclaredType::Datetime if !listed => Read::Str,
            DeclaredType::Bool if !listed => {
                return self
                    .value
                    .as_bool()
                    .map(FilterBind::Bool)
                    .ok_or_else(refused);
            }
            DeclaredType::Datetime | DeclaredType::Bool => return Err(refused()),
        };

        self.bound(read).ok_or_else(refused)
    }

    pub(super) fn bind(&self, source: Source<'_>) -> Result<FilterBind, MetricQueryError> {
        let read = match self.r#type {
            FieldType::String => Read::Str,
            FieldType::Int => Read::Int,
            FieldType::Float => Read::Float,
        };

        self.bound(read)
            .ok_or_else(|| MetricQueryError::FilterValue(source.name().to_owned()))
    }

    fn bound(&self, read: Read) -> Option<FilterBind> {
        if self.op != FilterOp::In {
            return read.one(&self.value);
        }

        let listed = self.value.as_array()?;
        if listed.is_empty() || listed.len() > MAX_LISTED_VALUES {
            return None;
        }
        let values: Option<Vec<FilterBind>> = listed.iter().map(|value| read.one(value)).collect();

        values.map(FilterBind::List)
    }
}

#[derive(Debug, Clone, Copy)]
enum Read {
    Str,
    Int,
    Float,
}

impl Read {
    fn one(self, value: &serde_json::Value) -> Option<FilterBind> {
        match self {
            Self::Str => value.as_str().map(|v| FilterBind::Str(v.to_owned())),
            Self::Int => value.as_i64().map(FilterBind::Int),
            Self::Float => value.as_f64().map(FilterBind::Float),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum FilterOp {
    Eq,
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
    In,
}

#[derive(Debug, Clone)]
pub(crate) enum FilterBind {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    List(Vec<FilterBind>),
}

impl FilterBind {
    #[cfg(test)]
    fn as_display_string(&self) -> String {
        match self {
            Self::Str(value) => value.clone(),
            Self::Int(value) => value.to_string(),
            Self::Float(value) => value.to_string(),
            Self::Bool(value) => value.to_string(),
            Self::List(values) => {
                let shown: Vec<String> = values.iter().map(Self::as_display_string).collect();
                format!("[{}]", shown.join(", "))
            }
        }
    }

    pub(super) fn bind_onto(
        &self,
        query: insight_clickhouse::ScopedQuery,
    ) -> insight_clickhouse::ScopedQuery {
        match self {
            Self::Str(value) => query.bind(value),
            Self::Int(value) => query.bind(value),
            Self::Float(value) => query.bind(value),
            Self::Bool(value) => query.bind(u8::from(*value)),
            Self::List(values) => query.bind(Listed(values)),
        }
    }
}

// INVARIANT: the driver writes a sequence as an array literal, which `IN` reads.
struct Listed<'a>(&'a [FilterBind]);

impl Serialize for Listed<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for value in self.0 {
            match value {
                FilterBind::Str(text) => sequence.serialize_element(text)?,
                FilterBind::Int(whole) => sequence.serialize_element(whole)?,
                FilterBind::Float(number) => sequence.serialize_element(number)?,
                FilterBind::Bool(flag) => sequence.serialize_element(&u8::from(*flag))?,
                FilterBind::List(inner) => sequence.serialize_element(&Listed(inner))?,
            }
        }
        sequence.end()
    }
}

#[cfg(test)]
impl PartialEq<String> for FilterBind {
    fn eq(&self, other: &String) -> bool {
        self.as_display_string() == *other
    }
}
