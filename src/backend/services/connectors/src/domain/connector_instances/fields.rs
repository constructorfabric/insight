use std::collections::BTreeMap;
use std::fmt::Write as _;

use chrono::NaiveDate;
use serde_json::{Map, Value};

use super::network;
use crate::domain::connector_catalog::{CatalogEntry, CatalogField, FieldType, ItemType};
use crate::domain::connector_schedules::validation::Violation;

const DATE_FORMAT: &str = "date";
const REGEX_FORMAT: &str = "regex";
const DATE_CHARS: usize = "YYYY-MM-DD".len();
const BYTES_PER_KIB: usize = 1024;
// INVARIANT: Kubernetes refuses a Secret whose data values hold more than 1 MiB.
const SECRET_DATA_MAX_BYTES: usize = 1024 * BYTES_PER_KIB;
const TEXT_MAX_BYTES: usize = 64 * BYTES_PER_KIB;
const DEFAULT_LIST_MAX_ITEMS: u64 = 1_000;
const REGEX_TEXT_MAX_BYTES: usize = 16 * BYTES_PER_KIB;
const REGEX_PROGRAM_MAX_BYTES: usize = 64 * BYTES_PER_KIB;
const FIELDS: &str = "fields";
const ECMASCRIPT_SPACE: &str =
    r"\t\n\v\f\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

const UNKNOWN: &str = "The connector has no field with this key.";
const REQUIRED: &str = "Enter a value. This field is required.";
const TEXT: &str = "Enter text.";
const INTEGER: &str = "Enter a whole number.";
const BOOLEAN: &str = "Enter true or false.";
const TEXTS: &str = "Enter a list of text values.";
const INTEGERS: &str = "Enter a list of whole numbers.";
const PATTERN: &str = "Enter a value in the form that the connector accepts.";
const DATE: &str = "Enter a date in the form YYYY-MM-DD.";
const REGEX: &str = "Enter a valid regular expression.";
const EMPTY_ITEM: &str = "Remove this empty item.";
const SEND_AGAIN: &str =
    "Enter this value again. A changed destination does not get a saved secret value.";

#[derive(Debug)]
pub(crate) struct Fields(BTreeMap<String, String>);

// INVARIANT: the string encoding that reconcile reads from a connector Secret
// (`extract_secret_data.py`). Both sides read `testdata/connector-secrets.json`.
#[derive(Debug)]
pub(crate) struct SecretData(BTreeMap<String, Vec<u8>>);

#[derive(Debug)]
pub(crate) struct StoredData(BTreeMap<String, Vec<u8>>);

impl Fields {
    pub(crate) fn validate(
        entry: &CatalogEntry,
        raw: &Map<String, Value>,
    ) -> Result<Self, Vec<Violation>> {
        Self::validate_kept(entry, raw, |_| false)
    }

    fn validate_kept(
        entry: &CatalogEntry,
        raw: &Map<String, Value>,
        kept: impl Fn(&CatalogField) -> bool,
    ) -> Result<Self, Vec<Violation>> {
        let mut violations: Vec<Violation> = raw
            .keys()
            .filter(|key| !in_catalog(entry, key))
            .map(|key| Violation::new(key.clone(), UNKNOWN))
            .collect();
        let mut fields = BTreeMap::new();
        for field in &entry.fields {
            let value = raw.get(&field.key).unwrap_or(&Value::Null);
            match parse(field, value) {
                Ok(Some(value)) => {
                    fields.insert(field.key.clone(), value);
                }
                Ok(None) if field.required && !kept(field) => {
                    violations.push(Violation::new(field.key.clone(), REQUIRED));
                }
                Ok(None) => {}
                Err(problem) => violations.push(Violation::new(field.key.clone(), problem)),
            }
        }
        let total_bytes: usize = fields.values().map(String::len).sum();
        if total_bytes > SECRET_DATA_MAX_BYTES {
            violations.push(Violation::new(FIELDS, too_large_together()));
        }
        if violations.is_empty() {
            return Ok(Self(fields));
        }
        violations.sort_by(|left, right| left.field.cmp(&right.field));
        Err(violations)
    }

    pub(crate) fn encode(&self) -> SecretData {
        let data = self
            .0
            .iter()
            .map(|(key, value)| (key.clone(), value.clone().into_bytes()))
            .collect();
        SecretData(data)
    }

    pub(crate) fn encode_over(
        &self,
        stored: &StoredData,
        patch: &Map<String, Value>,
    ) -> SecretData {
        let SecretData(mut data) = self.encode();
        let untouched = stored.0.iter().filter(|(key, _)| !patch.contains_key(*key));
        for (key, value) in untouched {
            data.insert(key.clone(), value.clone());
        }
        SecretData(data)
    }
}

impl SecretData {
    pub(crate) fn entries(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.0
    }
}

impl PartialEq<SecretData> for StoredData {
    fn eq(&self, other: &SecretData) -> bool {
        self.0 == other.0
    }
}

impl StoredData {
    pub(crate) fn new(data: BTreeMap<String, Vec<u8>>) -> Self {
        Self(data)
    }

    fn text(&self, key: &str) -> Option<&str> {
        let text = std::str::from_utf8(self.0.get(key)?).ok()?;
        (!text.is_empty()).then_some(text)
    }

    fn is_set(&self, key: &str) -> bool {
        self.0.get(key).is_some_and(|value| !value.is_empty())
    }

    pub(crate) fn plain_fields(&self, entry: &CatalogEntry) -> BTreeMap<String, Value> {
        entry
            .fields
            .iter()
            .filter(|field| !field.secret)
            .filter_map(|field| Some((field.key.clone(), decode(field, self.text(&field.key)?))))
            .collect()
    }

    pub(crate) fn secret_fields(&self, entry: &CatalogEntry) -> BTreeMap<String, bool> {
        entry
            .fields
            .iter()
            .filter(|field| field.secret)
            .map(|field| (field.key.clone(), self.is_set(&field.key)))
            .collect()
    }

    // SAFETY: an admin must not send a secret value that someone else saved to
    // a destination that the admin chooses.
    pub(crate) fn secrets_to_send_again(
        &self,
        entry: &CatalogEntry,
        patch: &Map<String, Value>,
    ) -> Vec<Violation> {
        let moved = entry
            .fields
            .iter()
            .filter(|field| field.network.is_some() || field.credential_route)
            .any(|field| {
                let stored = self
                    .text(&field.key)
                    .map_or(Value::Null, |text| decode(field, text));
                patch.get(&field.key).is_some_and(|sent| *sent != stored)
            });
        if !moved {
            return Vec::new();
        }
        entry
            .fields
            .iter()
            .filter(|field| field.secret && !patch.contains_key(&field.key))
            .map(|field| Violation::new(field.key.clone(), SEND_AGAIN))
            .collect()
    }

    // INVARIANT: a GET serves a secret with bytes that are not UTF-8 text as set, so a
    // change of another field keeps it and does not ask for it.
    pub(crate) fn validate_patch(
        &self,
        entry: &CatalogEntry,
        patch: &Map<String, Value>,
    ) -> Result<Fields, Vec<Violation>> {
        Fields::validate_kept(entry, &self.apply_merge_patch(entry, patch), |field| {
            field.secret && !patch.contains_key(&field.key) && self.is_set(&field.key)
        })
    }

    fn apply_merge_patch(
        &self,
        entry: &CatalogEntry,
        patch: &Map<String, Value>,
    ) -> Map<String, Value> {
        let mut merged: Map<String, Value> = entry
            .fields
            .iter()
            .filter_map(|field| Some((field.key.clone(), decode(field, self.text(&field.key)?))))
            .collect();
        for (key, value) in patch {
            if in_catalog(entry, key) && value.is_null() {
                merged.remove(key);
            } else {
                merged.insert(key.clone(), value.clone());
            }
        }
        merged
    }
}

fn in_catalog(entry: &CatalogEntry, key: &str) -> bool {
    entry.fields.iter().any(|field| field.key == key)
}

fn parse(field: &CatalogField, value: &Value) -> Result<Option<String>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let stored = match field.field_type {
        FieldType::String => {
            let text = value.as_str().ok_or(TEXT)?;
            if text.trim().is_empty() {
                return Ok(None);
            }
            check_text(field, text)?;
            text.to_owned()
        }
        FieldType::Integer => {
            let number = value.as_i64().ok_or(INTEGER)?;
            check_number(field, number)?;
            number.to_string()
        }
        FieldType::Boolean => value.as_bool().ok_or(BOOLEAN)?.to_string(),
        FieldType::Array => {
            let items = value.as_array().ok_or_else(|| list_problem(field))?;
            if items.is_empty() {
                return Ok(None);
            }
            check_count(field, items.len())?;
            parse_list(field, items)?
        }
    };
    Ok(Some(stored))
}

fn parse_list(field: &CatalogField, items: &[Value]) -> Result<String, String> {
    let typed = match field.items.unwrap_or(ItemType::String) {
        ItemType::String => items.iter().all(Value::is_string),
        ItemType::Integer => items.iter().all(|item| item.as_i64().is_some()),
    };
    if !typed {
        return Err(list_problem(field).to_owned());
    }

    let texts = || items.iter().filter_map(Value::as_str);
    check_regex_bytes(field, texts().map(str::len).sum())?;

    let check_form = form_check(field);
    for (number, item) in (1..).zip(texts()) {
        let checked = if item.trim().is_empty() {
            Err(EMPTY_ITEM)
        } else {
            check_form(item)
        };
        checked.map_err(|problem| format!("Item {number}: {problem}"))?;
    }
    Ok(Value::from(items).to_string())
}

fn list_problem(field: &CatalogField) -> &'static str {
    match field.items.unwrap_or(ItemType::String) {
        ItemType::String => TEXTS,
        ItemType::Integer => INTEGERS,
    }
}

fn check_text(field: &CatalogField, text: &str) -> Result<(), String> {
    if text.len() > TEXT_MAX_BYTES {
        return Err(format!(
            "Enter a value of {} KiB or less.",
            TEXT_MAX_BYTES / BYTES_PER_KIB
        ));
    }
    check_length(field, text.chars().count())?;
    check_regex_bytes(field, text.len())?;
    form_check(field)(text)?;
    Ok(())
}

// SAFETY: the parser of an expression has no limit on memory and CPU time of its own.
fn check_regex_bytes(field: &CatalogField, bytes: usize) -> Result<(), String> {
    if field.format.as_deref() == Some(REGEX_FORMAT) && bytes > REGEX_TEXT_MAX_BYTES {
        return Err(format!(
            "Enter {} KiB of regular expressions or less.",
            REGEX_TEXT_MAX_BYTES / BYTES_PER_KIB
        ));
    }
    Ok(())
}

fn form_check(field: &CatalogField) -> impl Fn(&str) -> Result<(), &'static str> {
    let pattern = field.pattern.as_deref().map(whole_value);
    move |text| {
        if let Some(pattern) = &pattern
            && !pattern.as_ref().is_ok_and(|pattern| pattern.is_match(text))
        {
            return Err(PATTERN);
        }
        match field.format.as_deref() {
            Some(DATE_FORMAT) if !is_date(text) => return Err(DATE),
            Some(REGEX_FORMAT) if !is_regex(text) => return Err(REGEX),
            _ => {}
        }
        field
            .network
            .map_or(Ok(()), |kind| network::check(kind, text))
    }
}

// INVARIANT: a part of an expression over the program limit ends the check, and the
// expression counts as valid. A fault in a later part stays unseen.
fn is_regex(text: &str) -> bool {
    let compiled = fancy_regex::RegexBuilder::new(&literal_brackets_in_classes(text))
        .delegate_size_limit(REGEX_PROGRAM_MAX_BYTES)
        .build();
    match compiled {
        Ok(_) => true,
        Err(fancy_regex::Error::CompileError(problem)) => match *problem {
            fancy_regex::CompileError::InnerError(problem) => problem.size_limit().is_some(),
            _ => false,
        },
        Err(_) => false,
    }
}

// WORKAROUND: fancy-regex reads `[` inside a character class as a nested class. Python
// reads it as a character.
fn literal_brackets_in_classes(expression: &str) -> String {
    let mut rewritten = String::with_capacity(expression.len());
    let mut chars = expression.chars().peekable();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                rewritten.push(c);
                rewritten.extend(chars.next());
            }
            '[' if in_class => rewritten.push_str(r"\["),
            '[' => {
                in_class = true;
                rewritten.push(c);
                rewritten.extend(chars.next_if_eq(&'^'));
                if chars.next_if_eq(&']').is_some() {
                    rewritten.push_str(r"\]");
                }
            }
            ']' => {
                in_class = false;
                rewritten.push(c);
            }
            _ => rewritten.push(c),
        }
    }
    rewritten
}

// INVARIANT: the browser reads a catalog pattern as an HTML `pattern`
// attribute, which must match the whole value.
fn whole_value(pattern: &str) -> Result<regex::Regex, regex::Error> {
    regex::Regex::new(&format!("^(?:{})$", ecmascript_classes(pattern)))
}

// WORKAROUND: the regex crate reads `\d`, `\w` and `\s` as Unicode classes. A
// browser reads `\d` and `\w` as ASCII and `\s` as the ECMAScript white space set.
fn ecmascript_classes(pattern: &str) -> String {
    let mut rewritten = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            rewritten.push(c);
            continue;
        }
        match chars.next() {
            Some('d') => rewritten.push_str("[0-9]"),
            Some('D') => rewritten.push_str("[^0-9]"),
            Some('w') => rewritten.push_str("[0-9A-Za-z_]"),
            Some('W') => rewritten.push_str("[^0-9A-Za-z_]"),
            Some('s') => _ = write!(rewritten, "[{ECMASCRIPT_SPACE}]"),
            Some('S') => _ = write!(rewritten, "[^{ECMASCRIPT_SPACE}]"),
            Some(other) => {
                rewritten.push(c);
                rewritten.push(other);
            }
            None => rewritten.push(c),
        }
    }
    rewritten
}

fn check_number(field: &CatalogField, number: i64) -> Result<(), String> {
    match (field.minimum, field.maximum) {
        (Some(least), _) if number < least => Err(format!("Enter a number of {least} or more.")),
        (_, Some(most)) if number > most => Err(format!("Enter a number of {most} or less.")),
        _ => Ok(()),
    }
}

fn check_length(field: &CatalogField, chars: usize) -> Result<(), String> {
    let chars = u64::try_from(chars).unwrap_or(u64::MAX);
    match (field.min_length, field.max_length) {
        (Some(least), _) if chars < least => Err(format!("Enter {least} characters or more.")),
        (_, Some(most)) if chars > most => Err(format!("Enter {most} characters or fewer.")),
        _ => Ok(()),
    }
}

fn check_count(field: &CatalogField, items: usize) -> Result<(), String> {
    let items = u64::try_from(items).unwrap_or(u64::MAX);
    let most = field.max_items.unwrap_or(DEFAULT_LIST_MAX_ITEMS);
    match field.min_items {
        Some(least) if items < least => Err(format!("Enter {least} items or more.")),
        _ if items > most => Err(format!("Enter {most} items or fewer.")),
        _ => Ok(()),
    }
}

fn too_large_together() -> String {
    format!(
        "The values together are larger than {} KiB. Enter shorter values.",
        SECRET_DATA_MAX_BYTES / BYTES_PER_KIB
    )
}

fn is_date(text: &str) -> bool {
    text.len() == DATE_CHARS && NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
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
