use std::collections::HashSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use utoipa::ToSchema;

use crate::domain::definition::DefinitionId;

pub(crate) mod assemble;
pub(crate) mod calculate;

#[cfg(test)]
mod tests;

const MAX_PILLARS: usize = 8;
const MAX_FACTORS: usize = 12;
const MAX_CONTEXT: usize = 8;
const MAX_BANDS: usize = 8;
const MAX_LABEL: usize = 80;
const MAX_NOTES: usize = 500;
const MAX_UNIT: usize = 24;
const MAX_SCORING_VERSION: usize = 24;
const MIN_WINSOR_SPAN: u8 = 50;

pub(crate) const DEFAULT_SCORING_VERSION: &str = "1.0";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum ConfigError {
    #[error("{0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScoringConfig {
    #[serde(default)]
    pub(crate) notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scoring_version: Option<String>,
    pub(crate) show_ranks: bool,
    pub(crate) normalization: Normalization,
    pub(crate) decomposition: Decomposition,
    pub(crate) winsor_low: u8,
    pub(crate) winsor_high: u8,
    pub(crate) min_factors: u32,
    pub(crate) min_peers: u32,
    pub(crate) bands: Vec<Band>,
    pub(crate) pillars: Vec<Pillar>,
    pub(crate) context: Vec<ContextMetric>,
}

// INVARIANT: org_relative is the only scale. A score is a winsorised percentile of the tenant.
// A second scale needs its own variant, its own test, and a stored-config migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Normalization {
    OrgRelative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Decomposition {
    Shapley,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Band {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) min: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pillar {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) weight: u16,
    pub(crate) factors: Vec<Factor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Factor {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) source: FactorSource,
    pub(crate) direction: Direction,
    pub(crate) weight: u16,
    #[serde(default)]
    pub(crate) unit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum FactorSource {
    Builtin { metric_key: String },
    Personal { metric_id: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ScoringDirection)]
pub(crate) enum Direction {
    HigherIsBetter,
    LowerIsBetter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContextMetric {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) description: String,
    pub(crate) format: ValueFormat,
    pub(crate) source: ContextSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ValueFormat {
    Number,
    Percent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ContextSource {
    Value {
        source: FactorSource,
    },
    Ratio {
        numerator: FactorSource,
        denominator: FactorSource,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PresetReadings {
    pub(crate) now: Vec<InputPerson>,
    pub(crate) prior: Vec<InputPerson>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InputPerson {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) factors: std::collections::BTreeMap<String, f64>,
    pub(crate) context: std::collections::BTreeMap<String, f64>,
}

impl ScoringConfig {
    pub(crate) fn parse(value: serde_json::Value) -> Result<Self, ConfigError> {
        let mut config: Self = serde_json::from_value(value)
            .map_err(|error| ConfigError::Invalid(format!("the config is not valid: {error}")))?;
        config.normalize()?;
        Ok(config)
    }

    pub(crate) fn label(&self) -> &str {
        self.scoring_version
            .as_deref()
            .unwrap_or(DEFAULT_SCORING_VERSION)
    }

    fn normalize(&mut self) -> Result<(), ConfigError> {
        self.notes = trimmed(&self.notes, "notes", MAX_NOTES)?;
        if let Some(version) = self.scoring_version.take() {
            let version = trimmed(&version, "scoring_version", MAX_SCORING_VERSION)?;
            if version.is_empty() {
                return Err(invalid("scoring_version is empty; omit it instead"));
            }
            self.scoring_version = Some(version);
        }
        if self.winsor_low > 100
            || self.winsor_high > 100
            || self.winsor_low >= self.winsor_high
            || self.winsor_high.saturating_sub(self.winsor_low) < MIN_WINSOR_SPAN
        {
            return Err(invalid(
                "winsor_low and winsor_high are from 0 to 100, low is below high, and they span at least 50 points",
            ));
        }
        if self.min_peers < 2 {
            return Err(invalid("min_peers must be at least 2"));
        }
        if self.pillars.is_empty() || self.pillars.len() > MAX_PILLARS {
            return Err(invalid("name between 1 and 8 pillars"));
        }
        if self.context.len() > MAX_CONTEXT {
            return Err(invalid("name at most 8 context metrics"));
        }
        check_bands(&mut self.bands)?;

        let mut ids = HashSet::new();
        let mut sources = HashSet::new();
        let mut factor_count: u32 = 0;
        let mut pillar_weight: u32 = 0;
        for pillar in &mut self.pillars {
            pillar.id = slug(&pillar.id, "pillar id")?;
            pillar.label = label(&pillar.label)?;
            claim(&mut ids, &pillar.id)?;
            if pillar.factors.is_empty() || pillar.factors.len() > MAX_FACTORS {
                return Err(invalid("each pillar names between 1 and 12 factors"));
            }
            if pillar.weight == 0 {
                return Err(invalid("a pillar weight is at least 1"));
            }
            pillar_weight += u32::from(pillar.weight);
            let mut factor_weight: u32 = 0;
            for factor in &mut pillar.factors {
                factor.id = slug(&factor.id, "factor id")?;
                factor.label = label(&factor.label)?;
                claim(&mut ids, &factor.id)?;
                check_source(&factor.source, &mut sources)?;
                factor.unit = match factor.unit.take() {
                    Some(unit) => Some(unit_label(&unit)?),
                    None => None,
                };
                if factor.weight == 0 {
                    return Err(invalid("a factor weight is at least 1"));
                }
                factor_weight += u32::from(factor.weight);
                factor_count += 1;
            }
            if factor_weight != 100 {
                return Err(invalid("factor weights in a pillar must sum to 100"));
            }
        }
        if pillar_weight != 100 {
            return Err(invalid("pillar weights must sum to 100"));
        }
        if self.min_factors == 0 || self.min_factors > factor_count {
            return Err(invalid(
                "min_factors must be at least 1 and at most the number of factors",
            ));
        }
        for context in &mut self.context {
            context.id = slug(&context.id, "context id")?;
            context.label = label(&context.label)?;
            context.description = trimmed(&context.description, "description", MAX_NOTES)?;
            if context.description.is_empty() {
                return Err(invalid("a context metric needs a description"));
            }
            claim(&mut ids, &context.id)?;
            match &context.source {
                ContextSource::Value { source } => check_source(source, &mut sources)?,
                ContextSource::Ratio {
                    numerator,
                    denominator,
                } => {
                    if numerator == denominator {
                        return Err(invalid("a context ratio uses two different metrics"));
                    }
                    check_source(numerator, &mut sources)?;
                    check_source(denominator, &mut sources)?;
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn referenced_metrics(config: &ScoringConfig) -> (Vec<String>, Vec<String>) {
    let mut builtin = Vec::new();
    let mut personal = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |source: &FactorSource| {
        let key = source_key(source);
        if !seen.insert(key) {
            return;
        }
        match source {
            FactorSource::Builtin { metric_key } => builtin.push(metric_key.clone()),
            FactorSource::Personal { metric_id } => personal.push(metric_id.clone()),
        }
    };
    for pillar in &config.pillars {
        for factor in &pillar.factors {
            push(&factor.source);
        }
    }
    for metric in &config.context {
        match &metric.source {
            ContextSource::Value { source } => push(source),
            ContextSource::Ratio {
                numerator,
                denominator,
            } => {
                push(numerator);
                push(denominator);
            }
        }
    }
    (builtin, personal)
}

pub(crate) fn source_key(source: &FactorSource) -> String {
    match source {
        FactorSource::Builtin { metric_key } => format!("builtin:{metric_key}"),
        FactorSource::Personal { metric_id } => format!("personal:{metric_id}"),
    }
}

fn check_bands(bands: &mut [Band]) -> Result<(), ConfigError> {
    if bands.len() < 2 || bands.len() > MAX_BANDS {
        return Err(invalid("name between 2 and 8 bands"));
    }
    let mut ids = HashSet::new();
    let mut previous: Option<u8> = None;
    for (index, band) in bands.iter_mut().enumerate() {
        band.id = slug(&band.id, "band id")?;
        band.label = label(&band.label)?;
        claim(&mut ids, &band.id)?;
        if index == 0 && band.min != 0 {
            return Err(invalid("the first band starts at 0"));
        }
        if let Some(earlier) = previous
            && band.min <= earlier
        {
            return Err(invalid("band thresholds increase"));
        }
        if band.min >= 100 {
            return Err(invalid("a band starts below 100"));
        }
        previous = Some(band.min);
    }
    Ok(())
}

fn check_source(source: &FactorSource, seen: &mut HashSet<String>) -> Result<(), ConfigError> {
    let key = match source {
        FactorSource::Builtin { metric_key } => {
            if !metric_key_ok(metric_key) {
                return Err(invalid("a built-in factor names a metric key"));
            }
            source_key(source)
        }
        FactorSource::Personal { metric_id } => {
            if DefinitionId::parse(metric_id).is_err() {
                return Err(invalid("a personal factor names a metric id"));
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

fn slug(value: &str, field: &str) -> Result<String, ConfigError> {
    let trimmed = value.trim();
    if trimmed.len() > 32 || !slug_ok(trimmed) {
        return Err(invalid(&format!("{field} is a short lowercase id")));
    }
    Ok(trimmed.to_owned())
}

fn slug_ok(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && chars.all(|char| char.is_ascii_lowercase() || char.is_ascii_digit() || char == '_')
}

fn metric_key_ok(value: &str) -> bool {
    let mut parts = value.split('.');
    let (Some(first), Some(second)) = (parts.next(), parts.next()) else {
        return false;
    };
    slug_ok(first) && slug_ok(second) && parts.all(slug_ok)
}

fn label(value: &str) -> Result<String, ConfigError> {
    let trimmed = trimmed(value, "label", MAX_LABEL)?;
    if trimmed.is_empty() {
        return Err(invalid("a label is required"));
    }
    Ok(trimmed)
}

fn unit_label(value: &str) -> Result<String, ConfigError> {
    let trimmed = trimmed(value, "unit", MAX_UNIT)?;
    if trimmed.is_empty() {
        return Err(invalid("a unit is empty; omit it instead"));
    }
    Ok(trimmed)
}

fn trimmed(value: &str, field: &str, max: usize) -> Result<String, ConfigError> {
    let trimmed = value.trim();
    if trimmed.chars().count() > max {
        return Err(invalid(&format!("{field} is at most {max} characters")));
    }
    Ok(trimmed.to_owned())
}

fn invalid(message: &str) -> ConfigError {
    ConfigError::Invalid(message.to_owned())
}

pub(crate) fn default_config() -> ScoringConfig {
    ScoringConfig::parse(
        serde_json::to_value(default_document()).unwrap_or(serde_json::Value::Null),
    )
    .unwrap_or_else(|_| fallback_default())
}

fn fallback_default() -> ScoringConfig {
    default_document()
}

#[expect(clippy::too_many_lines)]
fn default_document() -> ScoringConfig {
    ScoringConfig {
        notes: "Coaching context for one person. Not a performance rating.".to_owned(),
        scoring_version: Some(DEFAULT_SCORING_VERSION.to_owned()),
        show_ranks: true,
        normalization: Normalization::OrgRelative,
        decomposition: Decomposition::Shapley,
        winsor_low: 5,
        winsor_high: 95,
        min_factors: 3,
        min_peers: 4,
        bands: vec![
            band("building", "Building", 0),
            band("developing", "Developing", 30),
            band("solid", "Solid", 50),
            band("strong", "Strong", 70),
        ],
        pillars: vec![
            pillar(
                "flow",
                "Flow",
                33,
                vec![factor(
                    "friction",
                    "Review wait",
                    builtin("git.review_wait_share"),
                    Direction::LowerIsBetter,
                    100,
                    Some("%"),
                )],
            ),
            pillar(
                "delivery",
                "Delivery",
                24,
                vec![
                    factor(
                        "merged",
                        "PRs merged",
                        builtin("git.default_branch_prs_merged"),
                        Direction::HigherIsBetter,
                        50,
                        Some("PRs"),
                    ),
                    factor(
                        "closed",
                        "Tasks closed",
                        builtin("tasks.closed"),
                        Direction::HigherIsBetter,
                        50,
                        Some("tasks"),
                    ),
                ],
            ),
            pillar(
                "craft",
                "Craft & rework",
                24,
                vec![
                    factor(
                        "abandonment",
                        "PR abandonment",
                        builtin("git.pr_abandonment_rate"),
                        Direction::LowerIsBetter,
                        50,
                        Some("%"),
                    ),
                    factor(
                        "unreviewed",
                        "Merges without approval",
                        builtin("git.merges_without_approval_rate"),
                        Direction::LowerIsBetter,
                        50,
                        Some("%"),
                    ),
                ],
            ),
            pillar(
                "engagement",
                "Engagement",
                19,
                vec![
                    factor(
                        "reviews",
                        "Reviews performed",
                        builtin("git.reviews_performed"),
                        Direction::HigherIsBetter,
                        20,
                        Some("reviews"),
                    ),
                    factor(
                        "coverage",
                        "Review coverage",
                        builtin("git.review_coverage"),
                        Direction::HigherIsBetter,
                        20,
                        Some("%"),
                    ),
                    factor(
                        "comments",
                        "Comments on others",
                        builtin("git.pr_comments_on_others"),
                        Direction::HigherIsBetter,
                        20,
                        Some("comments"),
                    ),
                    factor(
                        "commits",
                        "Commits",
                        builtin("git.default_branch_commits"),
                        Direction::HigherIsBetter,
                        20,
                        Some("commits"),
                    ),
                    factor(
                        "opened",
                        "PRs opened",
                        builtin("git.default_branch_prs_created"),
                        Direction::HigherIsBetter,
                        20,
                        Some("PRs"),
                    ),
                ],
            ),
        ],
        context: Vec::new(),
    }
}

fn band(id: &str, label: &str, min: u8) -> Band {
    Band {
        id: id.to_owned(),
        label: label.to_owned(),
        min,
    }
}

fn pillar(id: &str, label: &str, weight: u16, factors: Vec<Factor>) -> Pillar {
    Pillar {
        id: id.to_owned(),
        label: label.to_owned(),
        weight,
        factors,
    }
}

fn factor(
    id: &str,
    label: &str,
    source: FactorSource,
    direction: Direction,
    weight: u16,
    unit: Option<&str>,
) -> Factor {
    Factor {
        id: id.to_owned(),
        label: label.to_owned(),
        source,
        direction,
        weight,
        unit: unit.map(str::to_owned),
    }
}

fn builtin(metric_key: &str) -> FactorSource {
    FactorSource::Builtin {
        metric_key: metric_key.to_owned(),
    }
}
