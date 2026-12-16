use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde_json::{Map, Value};

use super::network;
use crate::domain::connector_catalog::{CatalogEntry, CatalogField, FieldType, ItemType};
use crate::domain::connector_schedules::validation::Violation;

const DATE_FORMAT: &str = "date";
const DATE_CHARS: usize = "YYYY-MM-DD".len();

const UNKNOWN: &str = "The connector has no field with this key.";
const REQUIRED: &str = "Enter a value. This field is required.";
const TEXT: &str = "Enter text.";
const INTEGER: &str = "Enter a whole number.";
const BOOLEAN: &str = "Enter true or false.";
const TEXTS: &str = "Enter a list of text values.";
const INTEGERS: &str = "Enter a list of whole numbers.";
const PATTERN: &str = "Enter a value in the form that the connector accepts.";
const DATE: &str = "Enter a date in the form YYYY-MM-DD.";
const JSON_TEXT: &str = "Enter text that is not a JSON list or object.";

#[derive(Debug)]
enum FieldValue {
    Text(String),
    Integer(i64),
    Boolean(bool),
    Texts(Vec<String>),
    Integers(Vec<i64>),
}

#[derive(Debug)]
pub(crate) struct Fields(BTreeMap<String, FieldValue>);

// INVARIANT: the string encoding that reconcile reads from a connector Secret
// (`extract_secret_data.py`). Both sides read `testdata/connector-secrets.json`.
#[derive(Debug)]
pub(crate) struct SecretData(BTreeMap<String, String>);

#[derive(Debug)]
pub(crate) struct StoredData(BTreeMap<String, String>);

impl Fields {
    pub(crate) fn validate(
        entry: &CatalogEntry,
        raw: &Map<String, Value>,
    ) -> Result<Self, Vec<Violation>> {
        let mut violations: Vec<Violation> = raw
            .keys()
            .filter(|key| !entry.fields.iter().any(|field| &field.key == *key))
            .map(|key| Violation::new(key.clone(), UNKNOWN))
            .collect();
        let mut fields = BTreeMap::new();
        for field in &entry.fields {
            let value = raw.get(&field.key).unwrap_or(&Value::Null);
            match parse(field, value) {
                Ok(Some(value)) => {
                    fields.insert(field.key.clone(), value);
                }
                Ok(None) if field.required => {
                    violations.push(Violation::new(field.key.clone(), REQUIRED));
                }
                Ok(None) => {}
                Err(problem) => violations.push(Violation::new(field.key.clone(), problem)),
            }
        }
        if violations.is_empty() {
            return Ok(Self(fields));
        }
        violations.sort_by(|left, right| left.field.cmp(&right.field));
        Err(violations)
    }

    pub(crate) fn encode(&self) -> SecretData {
        SecretData(
            self.0
                .iter()
                .map(|(key, value)| (key.clone(), encode(value)))
                .collect(),
        )
    }
}

impl SecretData {
    pub(crate) fn entries(&self) -> &BTreeMap<String, String> {
        &self.0
    }
}

impl StoredData {
    pub(crate) fn new(data: BTreeMap<String, String>) -> Self {
        Self(data)
    }

    pub(crate) fn plain_fields(&self, entry: &CatalogEntry) -> BTreeMap<String, Value> {
        entry
            .fields
            .iter()
            .filter(|field| !field.secret)
            .filter_map(|field| Some((field.key.clone(), decode(field, self.0.get(&field.key)?))))
            .collect()
    }

    pub(crate) fn secret_fields(&self, entry: &CatalogEntry) -> BTreeMap<String, bool> {
        entry
            .fields
            .iter()
            .filter(|field| field.secret)
            .map(|field| {
                let set = self
                    .0
                    .get(&field.key)
                    .is_some_and(|value| !value.is_empty());
                (field.key.clone(), set)
            })
            .collect()
    }

    pub(crate) fn secret_values<'a>(&'a self, entry: &CatalogEntry) -> Vec<&'a str> {
        entry
            .fields
            .iter()
            .filter(|field| field.secret)
            .filter_map(|field| self.0.get(&field.key).map(String::as_str))
            .collect()
    }

    pub(crate) fn apply_merge_patch(
        &self,
        entry: &CatalogEntry,
        patch: &Map<String, Value>,
    ) -> Map<String, Value> {
        let mut merged: Map<String, Value> = entry
            .fields
            .iter()
            .filter_map(|field| Some((field.key.clone(), decode(field, self.0.get(&field.key)?))))
            .collect();
        for (key, value) in patch {
            let known = entry.fields.iter().any(|field| &field.key == key);
            if known && value.is_null() {
                merged.remove(key);
            } else {
                merged.insert(key.clone(), value.clone());
            }
        }
        merged
    }
}

fn parse(field: &CatalogField, value: &Value) -> Result<Option<FieldValue>, &'static str> {
    if value.is_null() {
        return Ok(None);
    }
    let parsed = match field.field_type {
        FieldType::String => {
            let text = value.as_str().ok_or(TEXT)?;
            if text.trim().is_empty() {
                return Ok(None);
            }
            check_text(field, text)?;
            FieldValue::Text(text.to_owned())
        }
        FieldType::Integer => FieldValue::Integer(value.as_i64().ok_or(INTEGER)?),
        FieldType::Boolean => FieldValue::Boolean(value.as_bool().ok_or(BOOLEAN)?),
        FieldType::Array => {
            let items = value.as_array().ok_or(list_problem(field))?;
            if items.is_empty() {
                return Ok(None);
            }
            parse_list(field, items)?
        }
    };
    Ok(Some(parsed))
}

fn parse_list(field: &CatalogField, items: &[Value]) -> Result<FieldValue, &'static str> {
    match field.items.unwrap_or(ItemType::String) {
        ItemType::String => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned).ok_or(TEXTS))
            .collect::<Result<_, _>>()
            .map(FieldValue::Texts),
        ItemType::Integer => items
            .iter()
            .map(|item| item.as_i64().ok_or(INTEGERS))
            .collect::<Result<_, _>>()
            .map(FieldValue::Integers),
    }
}

fn list_problem(field: &CatalogField) -> &'static str {
    match field.items.unwrap_or(ItemType::String) {
        ItemType::String => TEXTS,
        ItemType::Integer => INTEGERS,
    }
}

fn check_text(field: &CatalogField, text: &str) -> Result<(), &'static str> {
    if is_json_list_or_object(text) {
        return Err(JSON_TEXT);
    }
    if let Some(pattern) = &field.pattern {
        let matches = regex::Regex::new(pattern).is_ok_and(|pattern| pattern.is_match(text));
        if !matches {
            return Err(PATTERN);
        }
    }
    if field.format.as_deref() == Some(DATE_FORMAT) && !is_date(text) {
        return Err(DATE);
    }
    if let Some(kind) = field.network {
        network::check(kind, text)?;
    }
    Ok(())
}

// INVARIANT: reconcile reads such text from a Secret as a list or an object
// (`extract_secret_data.py`), so the connector would get another type.
fn is_json_list_or_object(text: &str) -> bool {
    matches!(
        serde_json::from_str(text),
        Ok(Value::Array(_) | Value::Object(_))
    )
}

fn is_date(text: &str) -> bool {
    text.len() == DATE_CHARS && NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
}

fn encode(value: &FieldValue) -> String {
    match value {
        FieldValue::Text(text) => text.clone(),
        FieldValue::Integer(number) => number.to_string(),
        FieldValue::Boolean(flag) => flag.to_string(),
        FieldValue::Texts(items) => Value::from(items.clone()).to_string(),
        FieldValue::Integers(items) => Value::from(items.clone()).to_string(),
    }
}

fn decode(field: &CatalogField, stored: &str) -> Value {
    let text = || Value::String(stored.to_owned());
    match field.field_type {
        FieldType::String => text(),
        FieldType::Integer => stored.parse::<i64>().map_or_else(|_| text(), Value::from),
        FieldType::Boolean => stored.parse::<bool>().map_or_else(|_| text(), Value::from),
        FieldType::Array => match serde_json::from_str::<Value>(stored) {
            Ok(list @ Value::Array(_)) => list,
            _ => text(),
        },
    }
}

#[cfg(test)]
mod tests;
