mod capability;
mod compiler;
mod cursor;
mod dto;
mod error;
mod export;
mod presentation;
mod query_limits;
mod row_shape;
mod sort;
mod validation;

pub(crate) use capability::load_capabilities;
pub(crate) use compiler::{compile_query, decode_evidence_rows};
pub(crate) use cursor::verify_evidence_snapshot;
#[cfg(test)]
pub(crate) use cursor::{EvidenceSnapshot, evidence_snapshot_id};
pub(crate) use dto::{
    EVIDENCE_QUERY_TIMEOUT_SECS, EvidencePlan, EvidenceQueryRow, MAX_EXPORT_ROWS,
    MetricDrilldownCapability, MetricDrilldownColumn, MetricDrilldownEntity,
    MetricDrilldownExportFormat, MetricDrilldownExportRequest, MetricDrilldownRecords,
    MetricDrilldownRequest, MetricDrilldownResponse, MetricDrilldownRow, MetricDrilldownSelection,
    ValidatedDrilldown, ValidatedMetricDrilldown,
};
pub(crate) use error::{export_internal, export_limit};
pub(crate) use export::{MAX_EXPORT_BYTES, build_export, export_filename};
pub(crate) use presentation::{build_response, presentation, presents_person};
pub(crate) use query_limits::{with_evidence_query_limits, with_system_evidence_query_limits};
pub(crate) use validation::{
    AuthorizedEntity, parse_person_entity, parse_person_ids, validate_export_request,
    validate_request,
};

#[cfg(test)]
pub(crate) mod test_support;
