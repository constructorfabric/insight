use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::domain::metric_definitions::definition::{AliasCollapse, MetricInputRole};
use crate::domain::not_ready::NotReadyReason;

use super::cursor::CursorKey;
use super::sort::MetricDrilldownSort;
use crate::domain::metric_definitions::{
    EvidenceGranularity, EvidencePresentation, EvidenceRelation, MetricDefinition,
};

pub(super) const DEFAULT_PAGE_LIMIT: usize = 100;
pub(super) const MAX_PAGE_LIMIT: usize = 250;
pub(super) const MAX_PERIOD_DAYS: i64 = 400;
pub(super) const MAX_FILTERS: usize = 10;
pub(super) const MAX_DISPLAY_DIMENSIONS: usize = 10;
pub(super) const MAX_ENTITY_PERSONS: usize = 1_000;
pub(super) const MAX_FILTER_VALUES: usize = 100;
pub(super) const MAX_FILTER_VALUE_BYTES: usize = 512;
pub(super) const MAX_SEARCH_BYTES: usize = 200;
pub const MAX_EXPORT_ROWS: usize = 50_000;
pub const EVIDENCE_QUERY_TIMEOUT_SECS: u64 = 45;
pub const EVIDENCE_QUERY_MEMORY_BYTES: usize = 256 * 1024 * 1024;
pub const EVIDENCE_QUERY_READ_BYTES: usize = 512 * 1024 * 1024;
pub const EVIDENCE_QUERY_RESULT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MetricDrilldownEntity {
    Person {
        id: String,
    },
    /// The records behind a figure a surface reports for a GROUP of people —
    /// an org rollup card, a team total. Every id is authorized individually,
    /// exactly as the single-person shape is.
    Persons {
        ids: Vec<String>,
    },
    Tenant {},
    #[serde(other, skip_serializing)]
    Unknown,
}

impl MetricDrilldownEntity {
    pub(crate) fn entity_type(&self) -> &'static str {
        match self {
            Self::Person { .. } | Self::Persons { .. } => "person",
            Self::Tenant {} => "tenant",
            Self::Unknown => "unknown",
        }
    }

    pub(crate) fn person_id(&self) -> Option<&str> {
        match self {
            Self::Person { id } => Some(id),
            Self::Persons { .. } | Self::Tenant {} | Self::Unknown => None,
        }
    }

    pub(crate) fn person_ids(&self) -> &[String] {
        match self {
            Self::Person { id } => std::slice::from_ref(id),
            Self::Persons { ids } => ids,
            Self::Tenant {} | Self::Unknown => &[],
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub struct MetricDrilldownPeriod {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub struct MetricDrilldownFilter {
    pub dimension: String,
    pub values: Vec<String>,
}

/// `counted` lists only the records in the numerator of a ratio. `all` lists
/// every record behind it. A metric that offers no choice refuses the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetricDrilldownRecords {
    Counted,
    All,
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
pub struct MetricDrilldownRequest {
    pub metric_key: String,
    pub entity: MetricDrilldownEntity,
    pub period: MetricDrilldownPeriod,
    #[serde(default)]
    pub filters: Vec<MetricDrilldownFilter>,
    #[serde(default)]
    pub display_dimensions: Vec<String>,
    #[serde(default)]
    pub sort: Option<MetricDrilldownSort>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub records: Option<MetricDrilldownRecords>,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetricDrilldownExportFormat {
    Csv,
    Xlsx,
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
pub struct MetricDrilldownExportRequest {
    pub metric_key: String,
    pub entity: MetricDrilldownEntity,
    pub period: MetricDrilldownPeriod,
    #[serde(default)]
    pub filters: Vec<MetricDrilldownFilter>,
    #[serde(default)]
    pub display_dimensions: Vec<String>,
    #[serde(default)]
    pub sort: Option<MetricDrilldownSort>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub records: Option<MetricDrilldownRecords>,
    pub format: MetricDrilldownExportFormat,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct MetricDrilldownSelection {
    pub metric_key: String,
    pub entity: MetricDrilldownEntity,
    pub period: MetricDrilldownPeriod,
    pub filters: Vec<MetricDrilldownFilter>,
    pub display_dimensions: Vec<String>,
    /// Always the effective order, never the caller's omission — a client that
    /// finds this field missing is talking to a server that cannot sort at all.
    pub sort: MetricDrilldownSort,
    pub search: Option<String>,
    /// The effective choice, also when the request states none. Absent when the
    /// metric offers no choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub records: Option<MetricDrilldownRecords>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetricDrilldownColumnType {
    String,
    Date,
    Number,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct MetricDrilldownColumn {
    pub key: String,
    pub label: String,
    pub r#type: MetricDrilldownColumnType,
    /// Whether the query can order by this column. A column the evidence row
    /// does not carry in a form SQL can compare is shown, not sorted.
    pub sortable: bool,
}

pub type PersonNames = BTreeMap<String, String>;

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct MetricDrilldownRow {
    pub values: BTreeMap<String, serde_json::Value>,
    pub links: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct MetricDrilldownCapability {
    pub granularity: Vec<EvidenceGranularity>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct MetricDrilldownResponse {
    pub selection: MetricDrilldownSelection,
    pub columns: Vec<MetricDrilldownColumn>,
    pub rows: Vec<MetricDrilldownRow>,
    pub next_cursor: Option<String>,
    /// Set when `rows` is empty because the relation behind this evidence has
    /// not been built yet. Absent on every answered read, including one that
    /// legitimately matched nothing — which is the distinction a reader needs
    /// to tell "no records" from "not collected yet".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_ready: Option<NotReadyReason>,
}

impl MetricDrilldownResponse {
    pub(crate) fn not_ready(
        selection: MetricDrilldownSelection,
        columns: Vec<MetricDrilldownColumn>,
        reason: NotReadyReason,
    ) -> Self {
        Self {
            selection,
            columns,
            rows: Vec::new(),
            next_cursor: None,
            not_ready: Some(reason),
        }
    }
}

impl toolkit::api::api_dto::RequestApiDto for MetricDrilldownRequest {}
impl toolkit::api::api_dto::RequestApiDto for MetricDrilldownExportRequest {}
impl toolkit::api::api_dto::ResponseApiDto for MetricDrilldownResponse {}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{MetricDrilldownRecords, MetricDrilldownRequest};
    use crate::domain::metric_definitions::RatioDenominatorAggregation;
    use crate::domain::metric_drilldown::test_support::{commit_input, ratio_over, validated};

    #[test]
    fn tenant_entity_needs_no_client_supplied_identifier() {
        let request = serde_json::from_value::<MetricDrilldownRequest>(json!({
            "metric_key": "ci.runs",
            "entity": { "type": "tenant" },
            "period": { "from": "2026-01-01", "to": "2026-01-31" },
            "limit": 100
        }));

        assert!(request.is_ok());
    }

    #[test]
    fn tenant_entity_rejects_client_supplied_identifier() {
        let request = serde_json::from_value::<MetricDrilldownRequest>(json!({
            "metric_key": "ci.runs",
            "entity": { "type": "tenant", "id": "default" },
            "period": { "from": "2026-01-01", "to": "2026-01-31" },
            "limit": 100
        }));

        assert!(request.is_err());
    }

    #[test]
    fn unknown_entity_type_reaches_domain_validation() {
        let request = serde_json::from_value::<MetricDrilldownRequest>(json!({
            "metric_key": "ci.runs",
            "entity": { "type": "team", "id": "team" },
            "period": { "from": "2026-01-01", "to": "2026-01-31" },
            "limit": 100
        }));

        assert!(request.is_ok());
    }

    #[test]
    fn a_selection_names_its_records_only_when_the_metric_offers_a_choice() {
        let served = |records| {
            let mut request = validated(ratio_over(commit_input, RatioDenominatorAggregation::Sum));
            request.selection.records = records;
            serde_json::to_value(&request.selection)
                .unwrap_or_else(|error| panic!("selection must serialize: {error}"))
        };

        assert_eq!(
            served(Some(MetricDrilldownRecords::Counted))["records"],
            "counted"
        );
        assert_eq!(served(Some(MetricDrilldownRecords::All))["records"], "all");
        assert!(
            served(None).get("records").is_none(),
            "an absent choice must not read as a choice of null"
        );
    }
}

#[derive(Debug)]
pub enum ValidatedDrilldown {
    Ready(Box<ValidatedMetricDrilldown>),
    NotReady(Box<NotReadyDrilldown>),
}

#[derive(Debug)]
pub struct NotReadyDrilldown {
    pub plan: EvidencePlan,
    pub selection: MetricDrilldownSelection,
    pub columns: Vec<MetricDrilldownColumn>,
    pub reason: NotReadyReason,
}

#[derive(Debug)]
pub struct ValidatedMetricDrilldown {
    pub selection: MetricDrilldownSelection,
    pub tenant_id: uuid::Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub limit: usize,
    pub cursor: Option<CursorKey>,
    pub search_person_ids: Vec<String>,
    pub plan: EvidencePlan,
    pub snapshot_id: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone)]
pub struct EvidencePlan {
    pub definition: MetricDefinition,
    pub relation: EvidenceRelation,
    pub source_key: String,
    pub inputs: Vec<EvidenceInput>,
}

#[derive(Debug, Clone)]
pub struct EvidenceInput {
    pub role: MetricInputRole,
    pub measure_key: String,
    pub alias_collapse: AliasCollapse,
    pub presentation: EvidencePresentation,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EvidenceQueryRow {
    pub role: String,
    pub person_id: String,
    pub sort_flag: u8,
    pub sort_value: String,
    pub entity_id: String,
    pub metric_date: String,
    pub observed_at: String,
    pub source_key: String,
    pub measure_key: String,
    pub record_id: String,
    pub record_kind: String,
    pub contribution: Option<f64>,
    pub numerator: Option<f64>,
    pub denominator: Option<f64>,
    pub subject_key: String,
    pub dimensions_json: String,
    pub details: serde_json::Value,
}

impl MetricDrilldownExportFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Xlsx => "xlsx",
        }
    }
}
