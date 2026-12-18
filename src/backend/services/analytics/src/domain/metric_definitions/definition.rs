use serde::{Deserialize, Serialize};

use crate::domain::query_gate::validate_custom_observation_sql;

pub(crate) const GOLD_DATABASE: &str = "insight";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetricDirection {
    HigherIsBetter,
    LowerIsBetter,
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetricFormat {
    Integer,
    Decimal,
    Currency,
    Percent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoValue {
    Zero,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetricComputation {
    Sum,
    Ratio,
    Median,
    Percentile,
    Stddev,
    DistinctCount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetricInputRole {
    Value,
    Numerator,
    Denominator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceGranularity {
    Event,
    SourceSummary,
    DerivedPopulation,
}

impl EvidenceGranularity {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::Event => "event",
            Self::SourceSummary => "source_summary",
            Self::DerivedPopulation => "derived_population",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "event" => Some(Self::Event),
            "source_summary" => Some(Self::SourceSummary),
            "derived_population" => Some(Self::DerivedPopulation),
            _ => None,
        }
    }
}

/// How one person's several source identities combine for a measure.
///
/// * `Sum` — additive work: two accounts' commits are that person's commits.
/// * `Max` — a per-day flag: two accounts active on one day is still one day.
/// * `Min` — an inverse flag: a day is meeting-free only if every account was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AliasCollapse {
    #[default]
    Sum,
    Max,
    Min,
}

impl AliasCollapse {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Max => "max",
            Self::Min => "min",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "sum" => Some(Self::Sum),
            "max" => Some(Self::Max),
            "min" => Some(Self::Min),
            _ => None,
        }
    }

    pub fn needs_pre_collapse(self) -> bool {
        !matches!(self, Self::Sum)
    }

    pub fn aggregate_fn(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Max => "max",
            Self::Min => "min",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetricOrigin {
    Builtin,
    Custom,
}

impl MetricOrigin {
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "builtin" => Some(Self::Builtin),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    ManagedObservation,
    CustomObservationSql,
}

impl SourceKind {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::ManagedObservation => "managed_observation",
            Self::CustomObservationSql => "custom_observation_sql",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "managed_observation" => Some(Self::ManagedObservation),
            "custom_observation_sql" => Some(Self::CustomObservationSql),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservationRelation(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomObservationSql {
    sql: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObservationSource {
    Managed(ObservationRelation),
    Custom(CustomObservationSql),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceRelation(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CohortSource {
    MetricEntityCohortsCurrent,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricDefinition {
    pub base: MetricBase,
    pub spec: ComputationSpec,
    pub transform: Option<ValueTransform>,
}

/// Affine + clamp shaping for a computed metric value:
/// `y = clamp(clamp_min, clamp_max, multiplier * x + offset)`.
/// Absent fields are identity (multiplier 1, offset 0, no bound).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ValueTransform {
    pub multiplier: Option<f64>,
    pub offset: Option<f64>,
    pub clamp_min: Option<f64>,
    pub clamp_max: Option<f64>,
}

impl ValueTransform {
    pub fn is_identity(&self) -> bool {
        self.multiplier.is_none()
            && self.offset.is_none()
            && self.clamp_min.is_none()
            && self.clamp_max.is_none()
    }

    /// Wraps a SQL value expression in an explicit NULL guard: ClickHouse
    /// least/greatest IGNORE NULL arguments (24.12+), so an unguarded clamp
    /// would resurrect an honest-null value as the clamp bound.
    pub fn wrap_sql(&self, expr: &str) -> String {
        let mut out = expr.to_owned();
        if let Some(multiplier) = self.multiplier {
            out = format!("{multiplier:?} * ({out})");
        }
        if let Some(offset) = self.offset {
            out = format!("({offset:?} + {out})");
        }
        if self.clamp_min.is_none() && self.clamp_max.is_none() {
            return out;
        }
        let mut clamped = out.clone();
        if let Some(clamp_min) = self.clamp_min {
            clamped = format!("greatest({clamp_min:?}, {clamped})");
        }
        if let Some(clamp_max) = self.clamp_max {
            clamped = format!("least({clamp_max:?}, {clamped})");
        }
        format!("if(({out}) IS NULL, NULL, {clamped})")
    }

    #[cfg(test)]
    pub fn apply(&self, value: f64) -> f64 {
        let mut out = self.multiplier.unwrap_or(1.0) * value + self.offset.unwrap_or(0.0);
        if let Some(clamp_min) = self.clamp_min {
            out = out.max(clamp_min);
        }
        if let Some(clamp_max) = self.clamp_max {
            out = out.min(clamp_max);
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricBase {
    pub key: String,
    pub label: String,
    pub short_label: Option<String>,
    pub description: Option<String>,
    pub explanation: Option<String>,
    pub entity_type: String,
    pub format: MetricFormat,
    pub unit: Option<String>,
    pub direction: MetricDirection,
    pub peer_cohort_key: Option<String>,
    pub allowed_dimensions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ComputationSpec {
    Sum {
        value: MetricInput,
    },
    Ratio {
        numerator: MetricInput,
        denominator: MetricInput,
        scale: f64,
        denominator_aggregation: RatioDenominatorAggregation,
        missing_numerator: MissingNumerator,
    },
    Median {
        value: MetricInput,
    },
    Percentile {
        value: MetricInput,
        q: f64,
    },
    Stddev {
        value: MetricInput,
    },
    DistinctCount {
        value: MetricInput,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RatioDenominatorAggregation {
    #[default]
    Sum,
    DistinctCount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingNumerator {
    #[default]
    Null,
    Zero,
}

impl MissingNumerator {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Zero => "zero",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "null" => Some(Self::Null),
            "zero" => Some(Self::Zero),
            _ => None,
        }
    }
}

impl RatioDenominatorAggregation {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::DistinctCount => "distinct_count",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "sum" => Some(Self::Sum),
            "distinct_count" => Some(Self::DistinctCount),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricInput {
    pub role: MetricInputRole,
    pub observation: ObservationSource,
    pub source_key: String,
    pub measure_key: String,
    pub alias_collapse: AliasCollapse,
}

impl MetricDefinition {
    pub fn key(&self) -> &str {
        self.base.key.as_str()
    }

    pub fn allowed_dimension(&self, dimension: &str) -> Option<&str> {
        self.base
            .allowed_dimensions
            .iter()
            .map(String::as_str)
            .find(|d| *d == dimension)
    }

    pub fn observation_source(&self) -> &ObservationSource {
        match &self.spec {
            ComputationSpec::Sum { value }
            | ComputationSpec::Median { value }
            | ComputationSpec::Percentile { value, .. }
            | ComputationSpec::Stddev { value }
            | ComputationSpec::DistinctCount { value } => &value.observation,
            ComputationSpec::Ratio { numerator, .. } => &numerator.observation,
        }
    }

    pub fn no_value(&self) -> NoValue {
        if self
            .transform
            .is_some_and(|transform| !transform.is_identity())
        {
            return NoValue::NotApplicable;
        }
        match &self.spec {
            ComputationSpec::Sum { .. } | ComputationSpec::DistinctCount { .. } => NoValue::Zero,
            ComputationSpec::Ratio { .. }
            | ComputationSpec::Median { .. }
            | ComputationSpec::Percentile { .. }
            | ComputationSpec::Stddev { .. } => NoValue::NotApplicable,
        }
    }
}

impl ComputationSpec {
    pub fn inputs(&self) -> Vec<&MetricInput> {
        match self {
            Self::Sum { value }
            | Self::Median { value }
            | Self::Percentile { value, .. }
            | Self::Stddev { value }
            | Self::DistinctCount { value } => {
                vec![value]
            }
            Self::Ratio {
                numerator,
                denominator,
                ..
            } => vec![numerator, denominator],
        }
    }
}

impl ObservationRelation {
    pub const DATABASE: &'static str = GOLD_DATABASE;

    pub fn parse(value: &str) -> Option<Self> {
        parse_relation(value, "_metric_observations").map(Self)
    }

    pub fn table_ref(&self) -> (&'static str, &str) {
        (Self::DATABASE, &self.0)
    }

    pub fn source_ref(&self) -> &str {
        &self.0
    }
}

impl CustomObservationSql {
    pub fn new(sql: String) -> Result<Self, String> {
        validate_custom_observation_sql(&sql)?;
        Ok(Self { sql })
    }

    pub fn as_str(&self) -> &str {
        &self.sql
    }

    /// The source as a subquery. The tenant predicate outside it only sees
    /// what the SQL emits, and the SQL can relabel any row it reads.
    ///
    /// SAFETY: run it only through `insight_clickhouse::Scoped`, which binds
    /// every table the SQL reads to the caller's tenant.
    pub fn render(&self) -> String {
        format!("(\n{}\n)", self.sql)
    }
}

impl ObservationSource {
    pub fn render_from_clause(&self) -> String {
        match self {
            Self::Managed(relation) => {
                let (database, table) = relation.table_ref();
                format!("{database}.{table}")
            }
            Self::Custom(sql) => sql.render(),
        }
    }

    pub fn source_ref(&self) -> &str {
        match self {
            Self::Managed(relation) => relation.source_ref(),
            Self::Custom(sql) => sql.as_str(),
        }
    }
}

impl EvidenceRelation {
    pub const DATABASE: &'static str = GOLD_DATABASE;

    pub fn parse(value: &str) -> Option<Self> {
        parse_relation(value, "_metric_evidence").map(Self)
    }

    pub fn table_ref(&self) -> (&'static str, &str) {
        (Self::DATABASE, &self.0)
    }

    pub fn source_ref(&self) -> &str {
        &self.0
    }
}

fn parse_relation(value: &str, suffix: &str) -> Option<String> {
    let family = value.strip_suffix(suffix)?;
    let mut chars = family.chars();
    let starts_alpha = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    (starts_alpha && rest_ok).then(|| value.to_owned())
}

impl CohortSource {
    pub fn table_ref(self) -> (&'static str, &'static str) {
        match self {
            Self::MetricEntityCohortsCurrent => (GOLD_DATABASE, "metric_entity_cohorts_current"),
        }
    }
}

impl MetricFormat {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::Integer => "integer",
            Self::Decimal => "decimal",
            Self::Currency => "currency",
            Self::Percent => "percent",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "integer" => Some(Self::Integer),
            "decimal" => Some(Self::Decimal),
            "currency" => Some(Self::Currency),
            "percent" => Some(Self::Percent),
            _ => None,
        }
    }
}

impl MetricDirection {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::HigherIsBetter => "higher_is_better",
            Self::LowerIsBetter => "lower_is_better",
            Self::Neutral => "neutral",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "higher_is_better" => Some(Self::HigherIsBetter),
            "lower_is_better" => Some(Self::LowerIsBetter),
            "neutral" => Some(Self::Neutral),
            _ => None,
        }
    }
}

impl MetricComputation {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Ratio => "ratio",
            Self::Median => "median",
            Self::Percentile => "percentile",
            Self::Stddev => "stddev",
            Self::DistinctCount => "distinct_count",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "sum" => Some(Self::Sum),
            "ratio" => Some(Self::Ratio),
            "median" => Some(Self::Median),
            "percentile" => Some(Self::Percentile),
            "stddev" => Some(Self::Stddev),
            "distinct_count" => Some(Self::DistinctCount),
            _ => None,
        }
    }
}

impl MetricInputRole {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::Numerator => "numerator",
            Self::Denominator => "denominator",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "value" => Some(Self::Value),
            "numerator" => Some(Self::Numerator),
            "denominator" => Some(Self::Denominator),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observation_relation_pins_the_naming_shape() {
        for valid in [
            "ai_metric_observations",
            "git_metric_observations",
            "task_tracking2_metric_observations",
        ] {
            let relation =
                ObservationRelation::parse(valid).unwrap_or_else(|| panic!("{valid} must parse"));
            assert_eq!(relation.table_ref(), ("insight", valid));
        }
        for invalid in [
            "",
            "_metric_observations",
            "metric_observations",
            "ai_metric_observations2",
            "Ai_metric_observations",
            "2ai_metric_observations",
            "ai-metric_observations",
            "insight.ai_metric_observations",
            "ai_metric_observations; DROP TABLE x",
        ] {
            assert!(
                ObservationRelation::parse(invalid).is_none(),
                "{invalid:?} must be rejected"
            );
        }
    }

    #[test]
    fn db_strings_round_trip() {
        for format in [
            MetricFormat::Integer,
            MetricFormat::Decimal,
            MetricFormat::Currency,
            MetricFormat::Percent,
        ] {
            assert_eq!(MetricFormat::from_db(format.as_db()), Some(format));
        }
        for direction in [
            MetricDirection::HigherIsBetter,
            MetricDirection::LowerIsBetter,
            MetricDirection::Neutral,
        ] {
            assert_eq!(MetricDirection::from_db(direction.as_db()), Some(direction));
        }
        for computation in [
            MetricComputation::Sum,
            MetricComputation::Ratio,
            MetricComputation::Median,
            MetricComputation::Percentile,
            MetricComputation::Stddev,
            MetricComputation::DistinctCount,
        ] {
            assert_eq!(
                MetricComputation::from_db(computation.as_db()),
                Some(computation)
            );
        }
        for role in [
            MetricInputRole::Value,
            MetricInputRole::Numerator,
            MetricInputRole::Denominator,
        ] {
            assert_eq!(MetricInputRole::from_db(role.as_db()), Some(role));
        }
        for granularity in [
            EvidenceGranularity::Event,
            EvidenceGranularity::SourceSummary,
            EvidenceGranularity::DerivedPopulation,
        ] {
            assert_eq!(
                EvidenceGranularity::from_db(granularity.as_db()),
                Some(granularity)
            );
        }
        assert_eq!(EvidenceGranularity::from_db("unknown"), None);
        for (value, origin) in [
            ("builtin", MetricOrigin::Builtin),
            ("custom", MetricOrigin::Custom),
        ] {
            assert_eq!(MetricOrigin::from_db(value), Some(origin));
        }
        assert_eq!(MetricOrigin::from_db("unknown"), None);
        let relation = ObservationRelation::parse("ai_metric_observations")
            .unwrap_or_else(|| panic!("builtin relation name must parse"));
        let (_, table) = relation.table_ref();
        assert_eq!(
            ObservationRelation::parse(table).as_ref(),
            Some(&relation),
            "table name must round-trip through parse"
        );
        for kind in [
            SourceKind::ManagedObservation,
            SourceKind::CustomObservationSql,
        ] {
            assert_eq!(SourceKind::from_db(kind.as_db()), Some(kind));
        }
        let evidence = EvidenceRelation::parse("ai_metric_evidence")
            .unwrap_or_else(|| panic!("builtin evidence must parse"));
        assert_eq!(evidence.table_ref(), ("insight", "ai_metric_evidence"));
        assert_eq!(evidence.source_ref(), "ai_metric_evidence");

        assert_eq!(
            CohortSource::MetricEntityCohortsCurrent.table_ref(),
            (GOLD_DATABASE, "metric_entity_cohorts_current")
        );
    }

    #[test]
    fn transform_wraps_sql_inside_out_and_applies_identically() {
        let fold = ValueTransform {
            multiplier: Some(-1.0),
            offset: Some(100.0),
            clamp_min: Some(0.0),
            clamp_max: Some(100.0),
        };
        assert_eq!(
            fold.wrap_sql("x"),
            "if(((100.0 + -1.0 * (x))) IS NULL, NULL, least(100.0, greatest(0.0, (100.0 + -1.0 * (x)))))"
        );
        assert_eq!(Some(fold.apply(30.0)), Some(70.0));
        assert_eq!(Some(fold.apply(250.0)), Some(0.0));
        assert_eq!(Some(fold.apply(-50.0)), Some(100.0));

        let clamp = ValueTransform {
            clamp_max: Some(100.0),
            ..ValueTransform::default()
        };
        assert_eq!(
            clamp.wrap_sql("y"),
            "if((y) IS NULL, NULL, least(100.0, y))"
        );
        assert_eq!(Some(clamp.apply(720_000.0)), Some(100.0));
        assert_eq!(Some(clamp.apply(42.0)), Some(42.0));
        assert!(ValueTransform::default().is_identity());
        assert!(!clamp.is_identity());
    }
}
