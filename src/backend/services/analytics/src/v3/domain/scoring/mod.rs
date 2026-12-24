use std::collections::{BTreeMap, BTreeSet, HashSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::v3::domain::definition::DefinitionId;

pub(crate) mod assemble;
pub(crate) mod calculate;
pub(crate) mod formula;
pub(crate) mod publish;
pub(crate) mod roles;
mod scale;

#[cfg(test)]
mod tests;

pub(crate) use formula::{
    IC_FORMULA_ID, IC_ROLE_ID, MANAGER_FORMULA_ID, MANAGER_ROLE_ID, SEED_RULE_ID, default_formula,
    manager_formula,
};

pub(crate) const DEFAULT_RUNS_KEPT: u64 = 90;
pub(crate) const DEFAULT_WINDOW_DAYS: u32 = 90;
pub(crate) const MAX_WINDOW_DAYS: u32 = 365;

const MAX_PILLARS: usize = 8;
const MAX_METRICS: usize = 12;
const MAX_BANDS: usize = 8;
const MAX_LABEL: usize = 80;
const MAX_UNIT: usize = 24;
const MAX_VERSION: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum ConfigError {
    #[error("{0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Formula {
    pub(crate) id: String,
    pub(crate) version: String,
    pub(crate) show_ranks: bool,
    pub(crate) bands: Vec<Band>,
    pub(crate) pillars: Vec<Pillar>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Band {
    pub(crate) name: String,
    pub(crate) from: u8,
    pub(crate) to: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pillar {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) weight: u16,
    pub(crate) metrics: Vec<MetricEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MetricEntry {
    #[serde(rename = "metric_id")]
    pub(crate) id: String,
    pub(crate) label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) unit: Option<String>,
    pub(crate) weight: u16,
    pub(crate) better: Better,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) no_value: Option<NoValue>,
    pub(crate) source: MetricSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Better {
    More,
    Less,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NoValue {
    #[default]
    Zero,
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum MetricSource {
    Builtin { metric_key: String },
    Personal { metric_id: String },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PresetReadings {
    pub(crate) now: Vec<InputPerson>,
    pub(crate) prior: Vec<InputPerson>,
    pub(crate) not_applicable: std::collections::HashSet<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InputPerson {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) values: BTreeMap<String, f64>,
    pub(crate) no_source_rows: BTreeSet<String>,
}

impl Formula {
    pub(crate) fn parse(value: serde_json::Value) -> Result<Self, ConfigError> {
        let mut formula: Self = serde_json::from_value(value)
            .map_err(|error| ConfigError::Invalid(format!("the formula is not valid: {error}")))?;
        formula.normalize()?;
        Ok(formula)
    }

    fn normalize(&mut self) -> Result<(), ConfigError> {
        self.id = uuid_id(&self.id, "formula id")?;
        self.version = version_label(&self.version)?;
        check_bands(&mut self.bands)?;

        if self.pillars.is_empty() || self.pillars.len() > MAX_PILLARS {
            return Err(invalid("name between 1 and 8 pillars"));
        }

        let mut ids = HashSet::new();
        let mut sources = HashSet::new();
        let mut pillar_weight: u32 = 0;
        for pillar in &mut self.pillars {
            pillar.id = uuid_id(&pillar.id, "pillar id")?;
            pillar.name = required_name(&pillar.name, "pillar name")?;
            claim(&mut ids, &pillar.id)?;
            if pillar.metrics.is_empty() || pillar.metrics.len() > MAX_METRICS {
                return Err(invalid("each pillar names between 1 and 12 metrics"));
            }
            if pillar.weight == 0 {
                return Err(invalid("a pillar weight is at least 1"));
            }
            pillar_weight += u32::from(pillar.weight);
            let mut metric_weight: u32 = 0;
            for metric in &mut pillar.metrics {
                metric.id = uuid_id(&metric.id, "metric id")?;
                metric.label = required_name(&metric.label, "metric label")?;
                claim(&mut ids, &metric.id)?;
                check_source(&metric.source, &mut sources)?;
                metric.unit = match metric.unit.take() {
                    Some(unit) => Some(unit_label(&unit)?),
                    None => None,
                };
                if metric.weight == 0 {
                    return Err(invalid("a metric weight is at least 1"));
                }
                metric_weight += u32::from(metric.weight);
            }
            if metric_weight != 100 {
                return Err(invalid("metric weights in a pillar must sum to 100"));
            }
        }
        if pillar_weight != 100 {
            return Err(invalid("pillar weights must sum to 100"));
        }
        Ok(())
    }
}

pub(crate) fn referenced_metrics(formula: &Formula) -> (Vec<String>, Vec<String>) {
    let mut builtin = Vec::new();
    let mut personal = Vec::new();
    let mut seen = HashSet::new();
    for pillar in &formula.pillars {
        for metric in &pillar.metrics {
            let key = source_key(&metric.source);
            if !seen.insert(key) {
                continue;
            }
            match &metric.source {
                MetricSource::Builtin { metric_key } => builtin.push(metric_key.clone()),
                MetricSource::Personal { metric_id } => personal.push(metric_id.clone()),
            }
        }
    }
    (builtin, personal)
}

pub(crate) fn less_is_better_builtins(formula: &Formula) -> Vec<String> {
    formula
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.metrics)
        .filter(|metric| metric.better == Better::Less)
        .filter_map(|metric| match &metric.source {
            MetricSource::Builtin { metric_key } => Some(metric_key.clone()),
            MetricSource::Personal { .. } => None,
        })
        .collect()
}

pub(crate) fn source_key(source: &MetricSource) -> String {
    match source {
        MetricSource::Builtin { metric_key } => format!("builtin:{metric_key}"),
        MetricSource::Personal { metric_id } => format!("personal:{metric_id}"),
    }
}

fn check_bands(bands: &mut [Band]) -> Result<(), ConfigError> {
    if bands.len() < 2 || bands.len() > MAX_BANDS {
        return Err(invalid("name between 2 and 8 bands"));
    }
    let mut names = HashSet::new();
    let mut previous_to: Option<u8> = None;
    for (index, band) in bands.iter_mut().enumerate() {
        band.name = required_name(&band.name, "band name")?;
        if !names.insert(band.name.to_ascii_lowercase()) {
            return Err(invalid("each band name is used once"));
        }
        if band.from > band.to {
            return Err(invalid("a band starts at or below its end"));
        }
        if index == 0 && band.from != 0 {
            return Err(invalid("the first band starts at 0"));
        }
        if let Some(earlier) = previous_to {
            let next = earlier.saturating_add(1);
            if band.from != next {
                return Err(invalid("band ranges meet and do not overlap"));
            }
        }
        previous_to = Some(band.to);
    }
    if previous_to != Some(100) {
        return Err(invalid("the last band ends at 100"));
    }
    Ok(())
}

fn check_source(source: &MetricSource, seen: &mut HashSet<String>) -> Result<(), ConfigError> {
    let key = match source {
        MetricSource::Builtin { metric_key } => {
            if !metric_key_ok(metric_key) {
                return Err(invalid("a built-in metric names a metric key"));
            }
            source_key(source)
        }
        MetricSource::Personal { metric_id } => {
            if DefinitionId::parse(metric_id).is_err() {
                return Err(invalid("a personal metric names a metric id"));
            }
            source_key(source)
        }
    };
    if !seen.insert(key) {
        return Err(invalid("each metric is used once"));
    }
    Ok(())
}

fn claim(ids: &mut HashSet<String>, id: &str) -> Result<(), ConfigError> {
    if ids.insert(id.to_owned()) {
        Ok(())
    } else {
        Err(invalid("each id is used once"))
    }
}

fn uuid_id(value: &str, field: &str) -> Result<String, ConfigError> {
    let Ok(id) = Uuid::parse_str(value.trim()) else {
        return Err(invalid(&format!("{field} is a UUID")));
    };
    Ok(id.hyphenated().to_string())
}

fn metric_key_ok(value: &str) -> bool {
    let mut parts = value.split('.');
    let (Some(first), Some(second)) = (parts.next(), parts.next()) else {
        return false;
    };
    slug_ok(first) && slug_ok(second) && parts.all(slug_ok)
}

fn slug_ok(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && chars.all(|char| char.is_ascii_lowercase() || char.is_ascii_digit() || char == '_')
}

fn required_name(value: &str, field: &str) -> Result<String, ConfigError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(invalid(&format!("a {field} is required")));
    }
    if trimmed.chars().count() > MAX_LABEL {
        return Err(invalid(&format!(
            "a {field} is at most {MAX_LABEL} characters"
        )));
    }
    Ok(trimmed.to_owned())
}

fn unit_label(value: &str) -> Result<String, ConfigError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(invalid("a unit is empty; omit it instead"));
    }
    if trimmed.chars().count() > MAX_UNIT {
        return Err(invalid(&format!("a unit is at most {MAX_UNIT} characters")));
    }
    Ok(trimmed.to_owned())
}

fn version_label(value: &str) -> Result<String, ConfigError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(invalid("version is empty"));
    }
    if trimmed.chars().count() > MAX_VERSION {
        return Err(invalid(&format!(
            "version is at most {MAX_VERSION} characters"
        )));
    }
    Ok(trimmed.to_owned())
}

fn invalid(message: &str) -> ConfigError {
    ConfigError::Invalid(message.to_owned())
}
