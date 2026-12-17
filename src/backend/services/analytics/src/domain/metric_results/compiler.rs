use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;

use serde::Deserialize;
use toolkit_security::SecurityContext;

use super::batch::{
    PeerPopulation, ResolvedGroupLimit, peer_aliases, period_alias, period_compare_alias,
};
use super::validation::{
    DateWindow, HISTOGRAM_BINS, ValidatedDimensionFilter, ValidatedEntitySelection,
    ValidatedMetricResultsRequest, query_row_limit,
};
use super::view::Bucket;
use crate::domain::metric_definitions::{
    AliasCollapse, CohortSource, ComputationSpec, MetricDefinition, MetricInput, MissingNumerator,
    ObservationSource, RatioDenominatorAggregation,
};

pub(crate) const UNKNOWN_DIMENSION_VALUE: &str = "__unknown__";
pub(crate) const UNKNOWN_DIMENSION_LABEL: &str = "Unknown";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueryBucket {
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

impl From<Bucket> for QueryBucket {
    fn from(bucket: Bucket) -> Self {
        match bucket {
            Bucket::Day => Self::Day,
            Bucket::Week => Self::Week,
            Bucket::Month => Self::Month,
        }
    }
}

pub(crate) const PERSON_MAP_RELATION: &str = "identity.person_map";

pub(crate) const ACCOUNT_ASSIGNMENT_RELATION: &str = "identity.account_assignment";

const EXCLUDED_PERSON_ID: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";

/// The median a reader means: the average of the two middle values on an even
/// sample. `quantileExact` takes an index instead, so it answers with the upper
/// middle — a person with two observations is reported at the slower of them,
/// and on a `lower_is_better` metric that always reads unfavourably.
/// `quantileExactInclusive` interpolates to the textbook definition and stays
/// exact, so nothing is approximated by a sketch. A percentile keeps
/// `quantileExact`: unlike the median it has no second definition to match.
/// #3362
const MEDIAN_AGGREGATE: &str = "quantileExactInclusiveIf";

const MEDIAN_AGGREGATE_OR_NULL: &str = "quantileExactInclusiveIfOrNull";

const RESOLVED_OBSERVATION_COLUMNS: &str = "insight_tenant_id, entity_type, source_key, measure_key, metric_date, observed_at, value, \
     subject_key, dimensions";

pub(crate) const MIN_PEER_POOL_FOR_DISCLOSURE: u32 = 5;

#[derive(Debug)]
pub struct CompiledQuery {
    pub sql: String,
    pub params: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct PeriodQueryRow {
    pub entity_id: String,
    pub value: Option<f64>,
    #[serde(default)]
    pub compare_to: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct TimeseriesQueryRow {
    pub entity_id: String,
    pub bucket_start: String,
    pub value: Option<f64>,
    #[serde(default)]
    pub numerator: Option<f64>,
    #[serde(default)]
    pub denominator: Option<f64>,
    pub is_total: u8,
    pub rank: Option<u32>,
    pub remainder: u8,
    pub group_label: Option<String>,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct RankingQueryRow {
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct PeerQueryRow {
    pub entity_id: String,
    pub target_value: Option<f64>,
    pub p25: Option<f64>,
    pub median: Option<f64>,
    pub p75: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub n: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct BreakdownQueryRow {
    pub entity_id: String,
    pub value: Option<f64>,
    #[serde(rename = "link_source_provider")]
    pub source_provider: Option<String>,
    #[serde(rename = "link_source_id")]
    pub source_id: Option<String>,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct SourcePresenceQueryRow {
    pub entity_id: String,
}

#[derive(Debug, Deserialize)]
pub struct UnattributedQueryRow {
    pub value: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct RollupQueryRow {
    pub value: Option<f64>,
    #[serde(default, deserialize_with = "optional_u64")]
    pub contributing_entity_count: Option<u64>,
    pub rank: Option<u32>,
    pub remainder: u8,
    pub group_label: Option<String>,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct HistogramQueryRow {
    pub entity_id: String,
    pub bin_idx: u32,
    pub entity_lo: f64,
    pub entity_hi: f64,
    #[serde(default, deserialize_with = "optional_u64")]
    pub bin_count: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct PooledHistogramQueryRow {
    pub bin_idx: u32,
    pub group_lo: f64,
    pub group_hi: f64,
    #[serde(default, deserialize_with = "optional_u64")]
    pub bin_count: Option<u64>,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

pub(crate) fn compile_period_batch_query(
    defs: &[&MetricDefinition],
    req: &ValidatedMetricResultsRequest,
    filters: &[ValidatedDimensionFilter],
) -> CompiledQuery {
    let mut params = Vec::new();
    let mut selects = item_value_selects(defs, &mut params, period_alias, primary_window(req));
    if let Some(compare_to) = req.compare_to {
        selects.push_str(&item_value_selects(
            defs,
            &mut params,
            period_compare_alias,
            Some(compare_to),
        ));
    }
    let read = batch_resolved_observation_from(defs, req, ScanScope::WithComparison, &mut params);
    let metric_scope =
        shared_observation_where_within(defs, req, filters, ScanScope::WithComparison, &mut params);
    let entity_scope = read.entity_scope(req, &mut params);
    let observation_table = &read.from;
    let limit = query_row_limit();
    let inner = format!(
        r"
        SELECT
            entity_id{selects}
        FROM {observation_table}
        WHERE {metric_scope}{entity_scope}
        GROUP BY entity_id
        LIMIT {limit}
        "
    );
    let sql = transformed_batch(defs, inner, req.compare_to.is_some());
    CompiledQuery { sql, params }
}

pub(crate) fn compile_source_presence_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
) -> CompiledQuery {
    let mut params = Vec::new();
    let read = resolved_observation_from(
        def.observation_source(),
        &PersonScope::Requested(req),
        &[],
        ScanScope::PrimaryOnly,
        &mut params,
    );
    params.push(req.tenant_id().to_string());
    params.push(def.source_key().to_owned());
    params.push(req.entity.entity_type().to_owned());
    let scan = scan_window_predicate(req, "metric_date", " ", ScanScope::PrimaryOnly, &mut params);
    let entity_scope = read.entity_scope(req, &mut params);
    let observation_table = &read.from;
    let tenant = TENANT_PREDICATE;
    let limit = query_row_limit();
    let sql = format!(
        r"
        SELECT
            entity_id
        FROM {observation_table}
        WHERE {tenant} AND source_key = ? AND entity_type = ? AND {scan}{entity_scope}
        GROUP BY entity_id
        LIMIT {limit}
        "
    );
    CompiledQuery { sql, params }
}

fn primary_window(req: &ValidatedMetricResultsRequest) -> Option<DateWindow> {
    req.compare_to.map(|_| DateWindow {
        from: req.from,
        to: req.to,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScanScope {
    PrimaryOnly,
    WithComparison,
}

impl ScanScope {
    fn windows(self, req: &ValidatedMetricResultsRequest) -> Vec<DateWindow> {
        let primary = DateWindow {
            from: req.from,
            to: req.to,
        };
        match (self, req.compare_to) {
            (Self::WithComparison, Some(compare_to)) => vec![primary, compare_to],
            (Self::WithComparison, None) | (Self::PrimaryOnly, _) => vec![primary],
        }
    }
}

fn scan_window_predicate(
    req: &ValidatedMetricResultsRequest,
    column: &str,
    separator: &str,
    scope: ScanScope,
    params: &mut Vec<String>,
) -> String {
    let mut terms = Vec::with_capacity(2);
    for window in scope.windows(req) {
        params.push(window.from.to_string());
        params.push(window.to.to_string());
        terms.push(format!(
            "{column} >= toDate(?){separator}AND {column} <= toDate(?)"
        ));
    }
    match terms.len() {
        1 => terms.into_iter().next().unwrap_or_default(),
        _ => format!(
            "({})",
            terms
                .into_iter()
                .map(|term| format!("({term})"))
                .collect::<Vec<_>>()
                .join(" OR ")
        ),
    }
}

fn window_term(window: Option<DateWindow>, params: &mut Vec<String>) -> String {
    match window {
        None => String::new(),
        Some(window) => {
            params.push(window.from.to_string());
            params.push(window.to.to_string());
            " AND metric_date >= toDate(?) AND metric_date <= toDate(?)".to_owned()
        }
    }
}

pub(crate) fn compile_timeseries_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    bucket: QueryBucket,
    dimensions: &[String],
    filters: &[ValidatedDimensionFilter],
    group_limit: Option<&ResolvedGroupLimit>,
) -> CompiledQuery {
    if let Some(group_limit) = group_limit {
        return compile_capped_timeseries_query(def, req, bucket, dimensions, filters, group_limit);
    }
    let (sides_select, sides_params) = ratio_sides_expr(def);
    let mut params = grouped_value_params(def);
    params.extend(sides_params);
    let read = single_resolved_observation_from(def, req, ScanScope::PrimaryOnly, &mut params);
    params.extend(metric_where_params(def, req));
    let filter_where = dimension_filter_where(filters, &mut params);
    let entity_scope = read.entity_scope(req, &mut params);
    let observation_table = &read.from;
    let bucket = bucket_expr(bucket);
    let (dim_select, dim_group) = dimension_select_group(dimensions);
    let bucket_group = if dim_group.is_empty() {
        format!("entity_id, {bucket}")
    } else {
        format!("entity_id, {bucket}, {dim_group}")
    };
    let total_group = if dim_group.is_empty() {
        "entity_id".to_owned()
    } else {
        format!("entity_id, {dim_group}")
    };
    let limit = query_row_limit();
    let value_expr = grouped_value_expr(def);
    let inner = format!(
        r"
        SELECT
            entity_id,
            toString({bucket}) AS bucket_start{dim_select},
            {value_expr} AS value{sides_select},
            toUInt8(grouping({bucket})) AS is_total,
            CAST(NULL AS Nullable(UInt32)) AS rank,
            toUInt8(0) AS remainder,
            CAST(NULL AS Nullable(String)) AS group_label
        FROM {observation_table} AS {OBS}
        WHERE {metric_where}
          {filter_where}{entity_scope}
        GROUP BY GROUPING SETS (({bucket_group}), ({total_group}))
        ORDER BY entity_id, is_total, bucket_start
        LIMIT {limit}
        ",
        metric_where = metric_where(def),
    );
    let sql = transformed_single(def, inner);
    CompiledQuery { sql, params }
}

pub(crate) fn compile_report_timeseries_query(
    def: &MetricDefinition,
    ctx: &SecurityContext,
    entity: ValidatedEntitySelection,
    from: chrono::NaiveDate,
    to: chrono::NaiveDate,
    bucket: QueryBucket,
) -> CompiledQuery {
    let request = ValidatedMetricResultsRequest {
        ctx: ctx.clone(),
        entity,
        from,
        to,
        metrics: Vec::new(),
        compare_to: None,
    };

    compile_timeseries_query(def, &request, bucket, &[], &[], None)
}

pub(crate) fn compile_group_ranking_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    dimensions: &[String],
    filters: &[ValidatedDimensionFilter],
    count: usize,
) -> CompiledQuery {
    let mut params = grouped_value_params(def);
    let read = single_resolved_observation_from(def, req, ScanScope::PrimaryOnly, &mut params);
    params.extend(metric_where_params(def, req));
    let filter_where = dimension_filter_where(filters, &mut params);
    let entity_scope = read.entity_scope(req, &mut params);
    let observation_table = &read.from;
    let (dim_select, dim_group, dim_order) = ranking_dimension_select_group(dimensions);
    let value_expr = grouped_value_expr(def);
    let inner = format!(
        r"
        SELECT
            {dim_select},
            {value_expr} AS value
        FROM {observation_table}
        WHERE {metric_where}
          {filter_where}{entity_scope}
        GROUP BY {dim_group}
        ",
        metric_where = metric_where(def),
    );
    let transformed = transformed_single(def, inner);
    let sql = format!(
        r"
        SELECT *
        FROM ({transformed})
        WHERE value IS NOT NULL
        ORDER BY value DESC, {dim_order}
        LIMIT {count}
        "
    );
    CompiledQuery { sql, params }
}

fn compile_capped_timeseries_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    bucket: QueryBucket,
    dimensions: &[String],
    filters: &[ValidatedDimensionFilter],
    group_limit: &ResolvedGroupLimit,
) -> CompiledQuery {
    let mut params = Vec::new();
    let read = single_resolved_observation_from(def, req, ScanScope::PrimaryOnly, &mut params);
    params.extend(metric_where_params(def, req));
    let filter_where = dimension_filter_where(filters, &mut params);
    let entity_scope = read.entity_scope(req, &mut params);
    let observation_table = &read.from;
    let bucket = bucket_expr(bucket);
    let raw_dimensions = dimensions.iter().enumerate().fold(
        String::new(),
        |mut raw_dimensions, (index, dimension)| {
            let _ = write!(
                raw_dimensions,
                ", {} AS raw_dim_{index}",
                dimension_value_expr(dimension)
            );
            raw_dimensions
        },
    );
    let rank_expr = capped_rank_expr(group_limit, dimensions.len(), &mut params);
    params.extend(grouped_value_params(def));
    let dimension_select = capped_dimension_select(group_limit, dimensions, &mut params);
    let value_expr = grouped_value_expr(def);
    let value = transformed(def, "value".to_owned());
    let remainder_filter = if group_limit.include_remainder {
        ""
    } else {
        "WHERE group_rank > 0"
    };
    let limit = query_row_limit();
    let sql = format!(
        r"
        WITH scoped AS (
            SELECT
                *,
                {bucket} AS bucket_start
                {raw_dimensions}
            FROM {observation_table}
            WHERE {metric_where}
              {filter_where}{entity_scope}
        ),
        ranked AS (
            SELECT
                *,
                {rank_expr} AS group_rank
            FROM scoped
        ),
        filtered AS (
            SELECT *
            FROM ranked
            {remainder_filter}
        ),
        aggregated AS (
            SELECT
                entity_id,
                bucket_start,
                group_rank,
                {value_expr} AS value,
                toUInt8(grouping(bucket_start)) AS is_total
            FROM filtered
            GROUP BY GROUPING SETS (
                (entity_id, bucket_start, group_rank),
                (entity_id, group_rank)
            )
        )
        SELECT
            entity_id,
            toString(bucket_start) AS bucket_start
            {dimension_select},
            {value} AS value,
            is_total,
            if(group_rank = 0, CAST(NULL AS Nullable(UInt32)), toNullable(group_rank)) AS rank,
            toUInt8(group_rank = 0) AS remainder,
            if(group_rank = 0, toNullable('Other'), CAST(NULL AS Nullable(String))) AS group_label
        FROM aggregated
        ORDER BY entity_id, group_rank, is_total, bucket_start
        LIMIT {limit}
        ",
        metric_where = metric_where(def),
    );
    CompiledQuery { sql, params }
}

fn capped_rank_expr(
    group_limit: &ResolvedGroupLimit,
    dimension_count: usize,
    params: &mut Vec<String>,
) -> String {
    if group_limit.groups.is_empty() {
        return "toUInt32(0)".to_owned();
    }
    let mut branches = Vec::with_capacity(group_limit.groups.len() * 2 + 1);
    for group in &group_limit.groups {
        let comparisons = (0..dimension_count)
            .map(|index| format!("raw_dim_{index} = ?"))
            .collect::<Vec<_>>()
            .join(" AND ");
        params.extend(
            group
                .dimensions
                .iter()
                .map(|dimension| dimension.value.clone()),
        );
        branches.push(format!("({comparisons})"));
        branches.push(format!("toUInt32({})", group.rank));
    }
    branches.push("toUInt32(0)".to_owned());
    format!("multiIf({})", branches.join(", "))
}

fn capped_dimension_select(
    group_limit: &ResolvedGroupLimit,
    dimensions: &[String],
    params: &mut Vec<String>,
) -> String {
    let mut select = String::new();
    for (index, _) in dimensions.iter().enumerate() {
        let (value_alias, label_alias) = dimension_aliases(index);
        if group_limit.groups.is_empty() {
            let _ = write!(
                select,
                ", CAST(NULL AS Nullable(String)) AS {value_alias}, CAST(NULL AS Nullable(String)) AS {label_alias}"
            );
            continue;
        }
        let mut value_branches = Vec::with_capacity(group_limit.groups.len() * 2 + 1);
        let mut label_branches = Vec::with_capacity(group_limit.groups.len() * 2 + 1);
        let mut values = Vec::with_capacity(group_limit.groups.len());
        let mut labels = Vec::with_capacity(group_limit.groups.len());
        for group in &group_limit.groups {
            let dimension = &group.dimensions[index];
            value_branches.push(format!("group_rank = {}", group.rank));
            value_branches.push("toNullable(?)".to_owned());
            values.push(dimension.value.clone());
            label_branches.push(format!("group_rank = {}", group.rank));
            match &dimension.label {
                Some(label) => {
                    label_branches.push("toNullable(?)".to_owned());
                    labels.push(label.clone());
                }
                None => label_branches.push("CAST(NULL AS Nullable(String))".to_owned()),
            }
        }
        params.extend(values);
        params.extend(labels);
        value_branches.push("CAST(NULL AS Nullable(String))".to_owned());
        label_branches.push("CAST(NULL AS Nullable(String))".to_owned());
        let _ = write!(
            select,
            ", multiIf({}) AS {value_alias}, multiIf({}) AS {label_alias}",
            value_branches.join(", "),
            label_branches.join(", ")
        );
    }
    select
}

pub(crate) fn compile_breakdown_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    dimensions: &[String],
    filters: &[ValidatedDimensionFilter],
) -> CompiledQuery {
    let mut params = Vec::new();
    let mut value_selects = String::new();
    for (staged, presence_alias, window) in breakdown_columns(req) {
        let expr = grouped_value_expr_within(def, window, &mut params);
        let _ = write!(
            value_selects,
            ",
            {expr} AS {staged}"
        );
        let (Some(window), Some(presence_alias)) = (window, presence_alias) else {
            continue;
        };
        let presence = window_presence_expr(window, &mut params);
        let _ = write!(
            value_selects,
            ",
            {presence} AS {presence_alias}"
        );
    }
    let read = single_resolved_observation_from(def, req, ScanScope::WithComparison, &mut params);
    let metric_where = metric_where_scanned(def, req, &mut params);
    let filter_where = dimension_filter_where(filters, &mut params);
    let entity_scope = read.entity_scope(req, &mut params);
    let observation_table = &read.from;
    let (dim_select, dim_group) = dimension_select_group(dimensions);
    let (source_select, source_group) = hidden_source_context(dimensions);
    let group = if dim_group.is_empty() {
        "entity_id".to_owned()
    } else {
        format!("entity_id, {dim_group}")
    };
    let group = format!("{group}{source_group}");
    let limit = query_row_limit();
    let inner = format!(
        r"
        SELECT
            entity_id{dim_select}{source_select}{value_selects}
        FROM {observation_table}
        WHERE {metric_where}
          {filter_where}{entity_scope}
        GROUP BY {group}
        ORDER BY entity_id
        LIMIT {limit}
        "
    );
    let sql = if req.compare_to.is_none() {
        transformed_single(def, inner)
    } else {
        projected_breakdown_columns(def, &inner)
    };
    CompiledQuery { sql, params }
}

/// INVARIANT: a windowed breakdown must NOT alias any aggregate `value`. The
/// aggregates read a column of that name, and a sibling's argument resolves to
/// the alias instead of the column — which ClickHouse rejects outright as an
/// aggregate inside an aggregate. The wire names are put back by
/// `projected_breakdown_columns`.
type BreakdownColumn = (&'static str, Option<&'static str>, Option<DateWindow>);

fn breakdown_columns(req: &ValidatedMetricResultsRequest) -> Vec<BreakdownColumn> {
    let Some(compare_to) = req.compare_to else {
        return vec![("value", None, None)];
    };
    let primary = DateWindow {
        from: req.from,
        to: req.to,
    };
    vec![
        (STAGED_VALUE, Some(PRESENT), Some(primary)),
        (STAGED_COMPARE, Some(PRESENT_COMPARE), Some(compare_to)),
    ]
}

const STAGED_VALUE: &str = "staged_value";
const STAGED_COMPARE: &str = "staged_compare";
pub(crate) const PRESENT: &str = "present";
pub(crate) const PRESENT_COMPARE: &str = "present_compare";
pub(crate) const VALUE_COMPARE: &str = "value_compare";

fn window_presence_expr(window: DateWindow, params: &mut Vec<String>) -> String {
    params.push(window.from.to_string());
    params.push(window.to.to_string());
    "countIf(metric_date >= toDate(?) AND metric_date <= toDate(?)) > 0".to_owned()
}

fn metric_where_scanned(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    params: &mut Vec<String>,
) -> String {
    let (source_key, measures) = match &def.spec {
        ComputationSpec::Sum { value }
        | ComputationSpec::Median { value }
        | ComputationSpec::Percentile { value, .. }
        | ComputationSpec::Stddev { value }
        | ComputationSpec::DistinctCount { value } => {
            (value.source_key.clone(), vec![value.measure_key.clone()])
        }
        ComputationSpec::Ratio {
            numerator,
            denominator,
            ..
        } => (
            numerator.source_key.clone(),
            vec![
                numerator.measure_key.clone(),
                denominator.measure_key.clone(),
            ],
        ),
    };
    let tenant = TENANT_PREDICATE;
    params.push(req.tenant_id().to_string());
    params.push(source_key);
    params.push(req.entity.entity_type().to_owned());
    let scan = scan_window_predicate(req, "metric_date", " ", ScanScope::WithComparison, params);
    let measure_predicate = if measures.len() == 1 {
        "measure_key = ?"
    } else {
        "measure_key IN (?, ?)"
    };
    for measure in measures {
        params.push(measure);
    }
    format!("{tenant} AND source_key = ? AND entity_type = ? AND {scan} AND {measure_predicate}")
}

fn projected_breakdown_columns(def: &MetricDefinition, inner: &str) -> String {
    let mut selects = String::new();
    for (staged, wire) in [(STAGED_VALUE, "value"), (STAGED_COMPARE, VALUE_COMPARE)] {
        let expr = transformed(def, staged.to_owned());
        let _ = write!(
            selects,
            ",
            {expr} AS {wire}"
        );
    }
    let excluded = format!("{STAGED_VALUE}, {STAGED_COMPARE}");
    format!(
        r"
        SELECT
            * EXCEPT ({excluded}){selects}
        FROM ({inner})
        "
    )
}

pub(crate) fn compile_rollup_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    dimensions: &[String],
    filters: &[ValidatedDimensionFilter],
    group_limit: Option<&ResolvedGroupLimit>,
) -> CompiledQuery {
    match group_limit {
        Some(group_limit) => {
            compile_capped_rollup_query(def, req, dimensions, filters, group_limit)
        }
        None => compile_uncapped_rollup_query(def, req, dimensions, filters),
    }
}

fn compile_uncapped_rollup_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    dimensions: &[String],
    filters: &[ValidatedDimensionFilter],
) -> CompiledQuery {
    let mut params = grouped_value_params(def);
    let read = single_resolved_observation_from(def, req, ScanScope::PrimaryOnly, &mut params);
    params.extend(metric_where_params(def, req));
    let filter_where = dimension_filter_where(filters, &mut params);
    let entity_scope = read.entity_scope(req, &mut params);
    let observation_table = &read.from;
    let (dim_select, dim_group, dim_order) = ranking_dimension_select_group(dimensions);
    let value_expr = grouped_value_expr(def);
    let limit = query_row_limit();
    let inner = format!(
        r"
        SELECT
            {dim_select},
            {value_expr} AS value,
            uniqExact(entity_id) AS contributing_entity_count,
            CAST(NULL AS Nullable(UInt32)) AS rank,
            toUInt8(0) AS remainder,
            CAST(NULL AS Nullable(String)) AS group_label
        FROM {observation_table}
        WHERE {metric_where}
          {filter_where}{entity_scope}
        GROUP BY {dim_group}
        ORDER BY {dim_order}
        LIMIT {limit}
        ",
        metric_where = metric_where(def),
    );
    let sql = transformed_single(def, inner);
    CompiledQuery { sql, params }
}

fn compile_capped_rollup_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    dimensions: &[String],
    filters: &[ValidatedDimensionFilter],
    group_limit: &ResolvedGroupLimit,
) -> CompiledQuery {
    let mut params = Vec::new();
    let read = single_resolved_observation_from(def, req, ScanScope::PrimaryOnly, &mut params);
    params.extend(metric_where_params(def, req));
    let filter_where = dimension_filter_where(filters, &mut params);
    let entity_scope = read.entity_scope(req, &mut params);
    let raw_dimensions = dimensions.iter().enumerate().fold(
        String::new(),
        |mut raw_dimensions, (index, dimension)| {
            let _ = write!(
                raw_dimensions,
                ", {} AS raw_dim_{index}",
                dimension_value_expr(dimension)
            );
            raw_dimensions
        },
    );
    let rank_expr = capped_rank_expr(group_limit, dimensions.len(), &mut params);
    params.extend(grouped_value_params(def));
    let dimension_select = capped_dimension_select(group_limit, dimensions, &mut params);
    let observation_table = &read.from;
    let value_expr = grouped_value_expr(def);
    let value = transformed(def, "value".to_owned());
    let remainder_filter = if group_limit.include_remainder {
        ""
    } else {
        "WHERE group_rank > 0"
    };
    let limit = query_row_limit();
    let sql = format!(
        r"
        WITH scoped AS (
            SELECT
                *
                {raw_dimensions}
            FROM {observation_table}
            WHERE {metric_where}
              {filter_where}{entity_scope}
        ),
        ranked AS (
            SELECT
                *,
                {rank_expr} AS group_rank
            FROM scoped
        ),
        filtered AS (
            SELECT *
            FROM ranked
            {remainder_filter}
        ),
        aggregated AS (
            SELECT
                group_rank,
                {value_expr} AS value,
                uniqExact(entity_id) AS contributing_entity_count
            FROM filtered
            GROUP BY group_rank
        )
        SELECT
            group_rank{dimension_select},
            {value} AS value,
            contributing_entity_count,
            if(group_rank = 0, CAST(NULL AS Nullable(UInt32)), toNullable(group_rank)) AS rank,
            toUInt8(group_rank = 0) AS remainder,
            if(group_rank = 0, toNullable('Other'), CAST(NULL AS Nullable(String))) AS group_label
        FROM aggregated
        ORDER BY group_rank = 0, group_rank
        LIMIT {limit}
        ",
        metric_where = metric_where(def),
    );
    CompiledQuery { sql, params }
}

fn grouped_value_expr(def: &MetricDefinition) -> String {
    match &def.spec {
        ComputationSpec::Sum { .. } => "sumIf(value, value IS NOT NULL)".to_owned(),
        ComputationSpec::Ratio {
            scale,
            denominator_aggregation,
            missing_numerator,
            ..
        } => {
            let denominator = ratio_denominator_expr(
                *denominator_aggregation,
                "measure_key = ? AND value IS NOT NULL",
                "measure_key = ? AND subject_key IS NOT NULL",
            );
            ratio_value_sql(
                *scale,
                "sumIfOrNull(value, measure_key = ? AND value IS NOT NULL)",
                &denominator,
                *missing_numerator,
            )
        }
        ComputationSpec::Median { .. } => {
            format!("{MEDIAN_AGGREGATE}(0.5)(value, value IS NOT NULL)")
        }
        ComputationSpec::Percentile { q, .. } => {
            format!("quantileExactIf({q})(value, value IS NOT NULL)")
        }
        ComputationSpec::Stddev { .. } => "stddevSampIf(value, value IS NOT NULL)".to_owned(),
        ComputationSpec::DistinctCount { .. } => {
            "toFloat64(uniqExactIf(subject_key, subject_key IS NOT NULL))".to_owned()
        }
    }
}

fn grouped_value_expr_within(
    def: &MetricDefinition,
    window: Option<DateWindow>,
    params: &mut Vec<String>,
) -> String {
    match &def.spec {
        ComputationSpec::Sum { .. } => {
            let window = window_term(window, params);
            format!("sumIf(value, value IS NOT NULL{window})")
        }
        ComputationSpec::Ratio {
            numerator,
            denominator,
            scale,
            denominator_aggregation,
            missing_numerator,
        } => {
            params.push(numerator.measure_key.clone());
            let numerator_window = window_term(window, params);
            params.push(denominator.measure_key.clone());
            let denominator_window = window_term(window, params);
            let denominator_sql = ratio_denominator_expr(
                *denominator_aggregation,
                &format!("measure_key = ? AND value IS NOT NULL{denominator_window}"),
                &format!("measure_key = ? AND subject_key IS NOT NULL{denominator_window}"),
            );
            ratio_value_sql(
                *scale,
                &format!(
                    "sumIfOrNull(value, measure_key = ? AND value IS NOT NULL{numerator_window})"
                ),
                &denominator_sql,
                *missing_numerator,
            )
        }
        ComputationSpec::Median { .. } => {
            let window = window_term(window, params);
            format!("{MEDIAN_AGGREGATE}(0.5)(value, value IS NOT NULL{window})")
        }
        ComputationSpec::Percentile { q, .. } => {
            let window = window_term(window, params);
            format!("quantileExactIf({q})(value, value IS NOT NULL{window})")
        }
        ComputationSpec::Stddev { .. } => {
            let window = window_term(window, params);
            format!("stddevSampIf(value, value IS NOT NULL{window})")
        }
        ComputationSpec::DistinctCount { .. } => {
            let window = window_term(window, params);
            format!("toFloat64(uniqExactIf(subject_key, subject_key IS NOT NULL{window}))")
        }
    }
}

pub(crate) fn compile_unattributed_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    filters: &[ValidatedDimensionFilter],
) -> CompiledQuery {
    let mut params = grouped_value_params(def);
    let read = resolved_observation_from(
        def.observation_source(),
        &PersonScope::Unattributed(req),
        &[],
        ScanScope::PrimaryOnly,
        &mut params,
    );
    params.extend(metric_where_params(def, req));
    let filter_where = dimension_filter_where(filters, &mut params);
    let observation_table = &read.from;
    let value_expr = grouped_value_expr(def);
    let inner = format!(
        r"
        SELECT
            {value_expr} AS value
        FROM {observation_table}
        WHERE {metric_where}
          {filter_where}
        ",
        metric_where = metric_where(def),
    );
    let sql = transformed_single(def, inner);
    CompiledQuery { sql, params }
}

pub(crate) fn compile_histogram_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    filters: &[ValidatedDimensionFilter],
) -> CompiledQuery {
    let mut params = grouped_value_params(def);
    let read = single_resolved_observation_from(def, req, ScanScope::PrimaryOnly, &mut params);
    params.extend(metric_where_params(def, req));
    let filter_where = dimension_filter_where(filters, &mut params);
    let entity_scope = read.entity_scope(req, &mut params);
    let observation_table = &read.from;
    let bins = HISTOGRAM_BINS;
    let max_bin = HISTOGRAM_BINS - 1;
    let limit = query_row_limit();
    let sql = format!(
        r"
        WITH raw_events AS (
            SELECT
                entity_id,
                assumeNotNull({event_value}) AS event_value
            FROM {observation_table}
            WHERE {metric_where}
              {filter_where}{entity_scope}
              AND value IS NOT NULL
        ),
        events AS (
            SELECT
                entity_id,
                event_value,
                min(event_value) OVER (PARTITION BY entity_id) AS entity_lo,
                max(event_value) OVER (PARTITION BY entity_id) AS entity_hi
            FROM raw_events
        )
        SELECT
            toString(assumeNotNull(events.entity_id)) AS entity_id,
            if(
                events.entity_hi = events.entity_lo,
                0,
                toUInt32(least({max_bin}, toInt64(floor(
                    (events.event_value - events.entity_lo) * {bins} / (events.entity_hi - events.entity_lo)
                ))))
            ) AS bin_idx,
            any(events.entity_lo) AS entity_lo,
            any(events.entity_hi) AS entity_hi,
            toUInt64(count()) AS bin_count
        FROM events
        GROUP BY entity_id, bin_idx
        ORDER BY entity_id, bin_idx
        LIMIT {limit}
        ",
        metric_where = metric_where(def),
        event_value = transformed(def, "value".to_owned()),
    );
    CompiledQuery { sql, params }
}

pub(crate) fn compile_pooled_histogram_query(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    dimensions: &[String],
    filters: &[ValidatedDimensionFilter],
) -> CompiledQuery {
    let mut params = grouped_value_params(def);
    let read = single_resolved_observation_from(def, req, ScanScope::PrimaryOnly, &mut params);
    params.extend(metric_where_params(def, req));
    let filter_where = dimension_filter_where(filters, &mut params);
    let entity_scope = read.entity_scope(req, &mut params);
    let observation_table = &read.from;
    let (dim_select, dim_group) = dimension_select_group(dimensions);
    let bins = HISTOGRAM_BINS;
    let max_bin = HISTOGRAM_BINS - 1;
    let limit = query_row_limit();
    let sql = format!(
        r"
        WITH raw_events AS (
            SELECT
                assumeNotNull({event_value}) AS event_value{dim_select}
            FROM {observation_table}
            WHERE {metric_where}
              {filter_where}{entity_scope}
              AND value IS NOT NULL
        ),
        events AS (
            SELECT
                *,
                min(event_value) OVER (PARTITION BY {dim_group}) AS group_lo,
                max(event_value) OVER (PARTITION BY {dim_group}) AS group_hi
            FROM raw_events
        )
        SELECT
            {dim_group},
            if(
                events.group_hi = events.group_lo,
                0,
                toUInt32(least({max_bin}, toInt64(floor(
                    (events.event_value - events.group_lo) * {bins} / (events.group_hi - events.group_lo)
                ))))
            ) AS bin_idx,
            any(events.group_lo) AS group_lo,
            any(events.group_hi) AS group_hi,
            toUInt64(count()) AS bin_count
        FROM events
        GROUP BY {dim_group}, bin_idx
        ORDER BY {dim_group}, bin_idx
        LIMIT {limit}
        ",
        metric_where = metric_where(def),
        event_value = transformed(def, "value".to_owned()),
    );
    CompiledQuery { sql, params }
}

// WORKAROUND: ClickHouse inlines a WITH body once per reference, so a second
// reference to entity_values re-scans the whole observation window. Both
// shapes reference it exactly once and extract the target's own value from
// the peer rows with a conditional aggregate.
pub(crate) fn compile_peer_batch_query(
    defs: &[&MetricDefinition],
    req: &ValidatedMetricResultsRequest,
    cohort_key: &str,
    peer_population: PeerPopulation,
    filters: &[ValidatedDimensionFilter],
) -> CompiledQuery {
    match peer_population {
        PeerPopulation::DeclaredCohort => {
            compile_declared_cohort_peer_batch_query(defs, req, cohort_key, filters)
        }
        PeerPopulation::Tenant => compile_tenant_peer_batch_query(defs, req, filters),
    }
}

fn compile_declared_cohort_peer_batch_query(
    defs: &[&MetricDefinition],
    req: &ValidatedMetricResultsRequest,
    cohort_key: &str,
    filters: &[ValidatedDimensionFilter],
) -> CompiledQuery {
    let mut params = Vec::new();
    push_cohort_scope(&mut params, req, cohort_key);
    params.extend(req.entity.entity_ids());
    push_cohort_scope(&mut params, req, cohort_key);
    let value_selects = item_value_selects(defs, &mut params, period_alias, None);
    let collapses = batch_alias_collapses(defs);
    let observation_table = resolved_observation_from(
        batch_observation_source(defs),
        &PersonScope::CohortMembers(req),
        &collapses,
        ScanScope::PrimaryOnly,
        &mut params,
    )
    .from;
    let metric_scope =
        shared_observation_where_within(defs, req, filters, ScanScope::PrimaryOnly, &mut params);

    let entity_id_params = placeholders(req.entity.len());
    let cohort_table = cohort_table(CohortSource::MetricEntityCohortsCurrent);
    let limit = query_row_limit();

    let carried = peer_carried_selects(defs);
    let stats_selects = per_target_aggregate_selects(defs);

    let tenant = TENANT_PREDICATE;

    let sql = format!(
        r"
        WITH
        targets AS (
            SELECT entity_id, cohort_id
            FROM {cohort_table}
            WHERE {tenant} AND entity_type = ?
              AND cohort_key = ?
              AND entity_id IN ({entity_id_params})
        ),
        cohort AS (
            SELECT entity_id, cohort_id
            FROM {cohort_table}
            WHERE {tenant} AND entity_type = ?
              AND cohort_key = ?
              AND cohort_id IN (SELECT cohort_id FROM targets)
        ),
        metric_values AS (
            SELECT
                entity_id{value_selects}
            FROM {observation_table}
            WHERE {metric_scope}
            GROUP BY entity_id
        ),
        entity_values AS (
            SELECT
                cohort.entity_id AS entity_id,
                cohort.cohort_id AS cohort_id{carried}
            FROM cohort
            LEFT JOIN metric_values
                ON metric_values.entity_id = cohort.entity_id
        )
        SELECT
            targets.entity_id AS entity_id{stats_selects}
        FROM targets
        LEFT JOIN entity_values AS peer
            ON peer.cohort_id = targets.cohort_id
        GROUP BY targets.entity_id
        LIMIT {limit}
        SETTINGS join_use_nulls = 1
        "
    );
    CompiledQuery { sql, params }
}

fn compile_tenant_peer_batch_query(
    defs: &[&MetricDefinition],
    req: &ValidatedMetricResultsRequest,
    filters: &[ValidatedDimensionFilter],
) -> CompiledQuery {
    let mut params = req.entity.entity_ids();
    let value_selects = item_value_selects(defs, &mut params, period_alias, None);
    let collapses = batch_alias_collapses(defs);
    let observation_table = resolved_observation_from(
        batch_observation_source(defs),
        &PersonScope::TenantWide(req),
        &collapses,
        ScanScope::PrimaryOnly,
        &mut params,
    )
    .from;
    let metric_scope =
        shared_observation_where_within(defs, req, filters, ScanScope::PrimaryOnly, &mut params);

    let entity_id_params = placeholders(req.entity.len());
    let limit = query_row_limit();

    let carried = peer_carried_selects(defs);
    let captured_tuple = captured_target_tuple(defs);
    let population_stat_selects = population_stat_selects(defs);
    let result_selects = tenant_result_selects(defs);

    let sql = format!(
        r"
        WITH
        targets AS (
            SELECT arrayJoin([{entity_id_params}]) AS entity_id
        ),
        metric_values AS (
            SELECT
                entity_id{value_selects}
            FROM {observation_table}
            WHERE {metric_scope}
            GROUP BY entity_id
        ),
        entity_values AS (
            SELECT
                entity_id{carried}
            FROM metric_values
        ),
        population_stats AS (
            SELECT
                groupArrayIf({captured_tuple}, peer.entity_id IN (SELECT entity_id FROM targets)) AS target_rows{population_stat_selects}
            FROM entity_values AS peer
        )
        SELECT
            targets.entity_id AS entity_id{result_selects}
        FROM targets
        CROSS JOIN population_stats
        LIMIT {limit}
        SETTINGS join_use_nulls = 1
        "
    );
    CompiledQuery { sql, params }
}

fn per_target_aggregate_selects(defs: &[&MetricDefinition]) -> String {
    let mut stats_selects = String::new();
    for item_index in 0..defs.len() {
        let value = period_alias(item_index);
        let aliases = peer_aliases(item_index);
        let _ = write!(
            stats_selects,
            ",
            maxIf(peer.{value}, peer.entity_id = targets.entity_id) AS {target}",
            target = aliases.target,
        );
        push_peer_stat_selects(&mut stats_selects, item_index);
    }
    stats_selects
}

fn peer_carried_selects(defs: &[&MetricDefinition]) -> String {
    let mut carried = String::new();
    for (item_index, def) in defs.iter().enumerate() {
        let value = period_alias(item_index);
        let carried_value = transformed(def, format!("metric_values.{value}"));
        let _ = write!(
            carried,
            ",
                {carried_value} AS {value}"
        );
    }
    carried
}

fn captured_target_tuple(defs: &[&MetricDefinition]) -> String {
    let mut tuple = "tuple(peer.entity_id".to_owned();
    for item_index in 0..defs.len() {
        let value = period_alias(item_index);
        let _ = write!(tuple, ", peer.{value}");
    }
    tuple.push(')');
    tuple
}

fn population_stat_selects(defs: &[&MetricDefinition]) -> String {
    let mut selects = String::new();
    for item_index in 0..defs.len() {
        push_peer_stat_selects(&mut selects, item_index);
    }
    selects
}

fn tenant_result_selects(defs: &[&MetricDefinition]) -> String {
    let mut result_selects = String::new();
    for item_index in 0..defs.len() {
        let aliases = peer_aliases(item_index);
        // SAFETY: arrayFirst yields the default tuple when the target was not
        // captured; its Nullable elements read NULL, so an unmeasured target
        // stays NULL. Element 1 is the entity id, values start at 2.
        let _ = write!(
            result_selects,
            ",
            tupleElement(arrayFirst(t -> t.1 = targets.entity_id, population_stats.target_rows), {position}) AS {target},
            population_stats.{p25} AS {p25},
            population_stats.{median} AS {median},
            population_stats.{p75} AS {p75},
            population_stats.{min} AS {min},
            population_stats.{max} AS {max},
            population_stats.{n} AS {n}",
            position = item_index + 2,
            target = aliases.target,
            p25 = aliases.p25,
            median = aliases.median,
            p75 = aliases.p75,
            min = aliases.min,
            max = aliases.max,
            n = aliases.n,
        );
    }
    result_selects
}

fn push_peer_stat_selects(selects: &mut String, item_index: usize) {
    let value = period_alias(item_index);
    let aliases = peer_aliases(item_index);
    let observed = format!("peer.{value} IS NOT NULL");
    let pool = format!("uniqExactIf(peer.entity_id, {observed})");
    let quantiles = format!("quantilesExactIf(0.25, 0.75)(peer.{value}, {observed})");
    let median_expr = format!("{MEDIAN_AGGREGATE}(0.5)(peer.{value}, {observed})");
    let _ = write!(
        selects,
        ",
            if({pool} >= {min_peer_n}, toNullable({quantiles}[1]), NULL) AS {p25},
            if({pool} >= {min_peer_n}, toNullable({median_expr}), NULL) AS {median},
            if({pool} >= {min_peer_n}, toNullable({quantiles}[2]), NULL) AS {p75},
            if({pool} >= {min_peer_n}, minIfOrNull(peer.{value}, {observed}), NULL) AS {min},
            if({pool} >= {min_peer_n}, maxIfOrNull(peer.{value}, {observed}), NULL) AS {max},
            toUInt64({pool}) AS {n}",
        p25 = aliases.p25,
        median = aliases.median,
        p75 = aliases.p75,
        min = aliases.min,
        max = aliases.max,
        n = aliases.n,
        min_peer_n = MIN_PEER_POOL_FOR_DISCLOSURE,
    );
}

fn item_value_selects(
    defs: &[&MetricDefinition],
    params: &mut Vec<String>,
    alias: impl Fn(usize) -> String,
    window: Option<DateWindow>,
) -> String {
    let mut selects = String::new();
    for (item_index, def) in defs.iter().enumerate() {
        let expr = item_value_expr(def, params, window);
        let _ = write!(
            selects,
            ",
                {expr} AS {alias}",
            alias = alias(item_index)
        );
    }
    selects
}

// sumIfOrNull, not sumIf: a plain sumIf yields 0 when the item matches no
// rows of an entity that has rows for other items, fabricating an
// observation the peer pool must not see. OrNull pins NULL-on-no-match.
fn item_value_expr(
    def: &MetricDefinition,
    params: &mut Vec<String>,
    window: Option<DateWindow>,
) -> String {
    match &def.spec {
        ComputationSpec::Sum { value } => {
            params.push(value.source_key.clone());
            params.push(value.measure_key.clone());
            let window = window_term(window, params);
            format!(
                "sumIfOrNull(value, source_key = ? AND measure_key = ? AND value IS NOT NULL{window})"
            )
        }
        ComputationSpec::Ratio {
            numerator,
            denominator,
            scale,
            denominator_aggregation,
            missing_numerator,
        } => {
            params.push(numerator.source_key.clone());
            params.push(numerator.measure_key.clone());
            let numerator_window = window_term(window, params);
            params.push(numerator.source_key.clone());
            params.push(denominator.measure_key.clone());
            let denominator_window = window_term(window, params);
            let denominator_sql = ratio_denominator_expr(
                *denominator_aggregation,
                &format!(
                    "source_key = ? AND measure_key = ? AND value IS NOT NULL{denominator_window}"
                ),
                &format!(
                    "source_key = ? AND measure_key = ? AND subject_key IS NOT NULL{denominator_window}"
                ),
            );
            ratio_value_sql(
                *scale,
                &format!(
                    "sumIfOrNull(value, source_key = ? AND measure_key = ? AND value IS NOT NULL{numerator_window})"
                ),
                &denominator_sql,
                *missing_numerator,
            )
        }
        ComputationSpec::Median { value } => {
            params.push(value.source_key.clone());
            params.push(value.measure_key.clone());
            let window = window_term(window, params);
            format!(
                "{MEDIAN_AGGREGATE_OR_NULL}(0.5)(value, source_key = ? AND measure_key = ? AND value IS NOT NULL{window})"
            )
        }
        ComputationSpec::Percentile { value, q } => {
            params.push(value.source_key.clone());
            params.push(value.measure_key.clone());
            let window = window_term(window, params);
            format!(
                "quantileExactIfOrNull({q})(value, source_key = ? AND measure_key = ? AND value IS NOT NULL{window})"
            )
        }
        ComputationSpec::Stddev { value } => {
            params.push(value.source_key.clone());
            params.push(value.measure_key.clone());
            let window = window_term(window, params);
            format!(
                "stddevSampIfOrNull(value, source_key = ? AND measure_key = ? AND value IS NOT NULL{window})"
            )
        }
        ComputationSpec::DistinctCount { value } => {
            params.push(value.source_key.clone());
            params.push(value.measure_key.clone());
            let window = window_term(window, params);
            // toFloat64 so the wide column is Float64, not a JSON-quoted
            // UInt64 (uniqExact's native type) the f64 row decoder rejects.
            // OrNull is preserved through the cast (NULL stays NULL).
            format!(
                "toFloat64(uniqExactIfOrNull(subject_key, source_key = ? AND measure_key = ? AND subject_key IS NOT NULL{window}))"
            )
        }
    }
}

const OBS: &str = "obs_src";

fn ratio_denominator_expr_over(
    aggregation: RatioDenominatorAggregation,
    sum_column: &str,
    distinct_column: &str,
    sum_condition: &str,
    distinct_condition: &str,
) -> String {
    match aggregation {
        RatioDenominatorAggregation::Sum => {
            format!("sumIf({sum_column}, {sum_condition})")
        }
        RatioDenominatorAggregation::DistinctCount => {
            format!("uniqExactIf({distinct_column}, {distinct_condition})")
        }
    }
}

fn ratio_value_sql(
    scale: f64,
    numerator: &str,
    denominator: &str,
    missing: MissingNumerator,
) -> String {
    let numerator = match missing {
        MissingNumerator::Null => numerator.to_owned(),
        MissingNumerator::Zero => format!("ifNull({numerator}, 0)"),
    };
    format!("{scale} * {numerator} / nullIf({denominator}, 0)")
}

fn ratio_denominator_expr(
    aggregation: RatioDenominatorAggregation,
    sum_condition: &str,
    distinct_condition: &str,
) -> String {
    match aggregation {
        RatioDenominatorAggregation::Sum => format!("sumIf(value, {sum_condition})"),
        RatioDenominatorAggregation::DistinctCount => {
            format!("uniqExactIf((entity_id, subject_key), {distinct_condition})")
        }
    }
}

fn transformed(def: &MetricDefinition, expr: String) -> String {
    match &def.transform {
        Some(transform) => transform.wrap_sql(&expr),
        None => expr,
    }
}

fn transformed_single(def: &MetricDefinition, inner: String) -> String {
    if def.transform.is_none() {
        return inner;
    }
    let value = transformed(def, "value".to_owned());
    format!(
        r"
        SELECT
            * EXCEPT (value),
            {value} AS value
        FROM ({inner})
        "
    )
}

fn transformed_batch(defs: &[&MetricDefinition], inner: String, compared: bool) -> String {
    if defs.iter().all(|def| def.transform.is_none()) {
        return inner;
    }
    let mut selects = String::new();
    for (item_index, def) in defs.iter().enumerate() {
        for value in [
            Some(period_alias(item_index)),
            compared.then(|| period_compare_alias(item_index)),
        ]
        .into_iter()
        .flatten()
        {
            let expr = transformed(def, value.clone());
            let _ = write!(selects, ", {expr} AS {value}");
        }
    }
    format!(
        r"
        SELECT
            entity_id{selects}
        FROM ({inner})
        "
    )
}

fn push_cohort_scope(
    params: &mut Vec<String>,
    req: &ValidatedMetricResultsRequest,
    cohort_key: &str,
) {
    params.push(req.tenant_id().to_string());
    params.push(req.entity.entity_type().to_owned());
    params.push(cohort_key.to_owned());
}

fn shared_observation_where_within(
    defs: &[&MetricDefinition],
    req: &ValidatedMetricResultsRequest,
    filters: &[ValidatedDimensionFilter],
    scope: ScanScope,
    params: &mut Vec<String>,
) -> String {
    params.push(req.tenant_id().to_string());
    params.push(req.entity.entity_type().to_owned());
    let scan = scan_window_predicate(req, "metric_date", " ", scope, params);
    let pairs = measure_pairs(defs);
    for (source_key, measure_key) in &pairs {
        params.push(source_key.clone());
        params.push(measure_key.clone());
    }
    let pair_placeholders = vec!["(?, ?)"; pairs.len()].join(", ");
    let tenant = TENANT_PREDICATE;
    let mut where_clause = format!(
        "{tenant} AND entity_type = ? AND {scan} AND (source_key, measure_key) IN ({pair_placeholders})"
    );
    where_clause.push_str(&dimension_filter_where(filters, params));
    where_clause
}

fn dimension_filter_where(
    filters: &[ValidatedDimensionFilter],
    params: &mut Vec<String>,
) -> String {
    let mut sql = String::new();
    for filter in filters {
        let values = placeholders(filter.values.len());
        let _ = write!(
            sql,
            " AND indexOf(dimensions.1, '{dimension}') > 0 AND dimensions.2[indexOf(dimensions.1, '{dimension}')] IN ({values})",
            dimension = filter.dimension,
        );
        params.extend(filter.values.iter().cloned());
    }
    sql
}

fn measure_pairs(defs: &[&MetricDefinition]) -> BTreeSet<(String, String)> {
    defs.iter()
        .flat_map(|def| match &def.spec {
            ComputationSpec::Sum { value }
            | ComputationSpec::Median { value }
            | ComputationSpec::Percentile { value, .. }
            | ComputationSpec::Stddev { value }
            | ComputationSpec::DistinctCount { value } => {
                vec![(value.source_key.clone(), value.measure_key.clone())]
            }
            ComputationSpec::Ratio {
                numerator,
                denominator,
                ..
            } => vec![
                (numerator.source_key.clone(), numerator.measure_key.clone()),
                (
                    numerator.source_key.clone(),
                    denominator.measure_key.clone(),
                ),
            ],
        })
        .collect()
}

fn batch_observation_source<'a>(defs: &'a [&MetricDefinition]) -> &'a ObservationSource {
    defs.first()
        .unwrap_or_else(|| unreachable!("batches are planned from at least one metric view"))
        .observation_source()
}

fn batch_resolved_observation_from(
    defs: &[&MetricDefinition],
    req: &ValidatedMetricResultsRequest,
    scope: ScanScope,
    params: &mut Vec<String>,
) -> ObservationRead {
    let def = defs
        .first()
        .unwrap_or_else(|| unreachable!("batches are planned from at least one metric view"));
    let collapses = batch_alias_collapses(defs);
    resolved_observation_from(
        def.observation_source(),
        &PersonScope::Requested(req),
        &collapses,
        scope,
        params,
    )
}

fn single_resolved_observation_from(
    def: &MetricDefinition,
    req: &ValidatedMetricResultsRequest,
    scope: ScanScope,
    params: &mut Vec<String>,
) -> ObservationRead {
    let defs = [def];
    let collapses = batch_alias_collapses(&defs);
    resolved_observation_from(
        def.observation_source(),
        &PersonScope::Requested(req),
        &collapses,
        scope,
        params,
    )
}

// INVARIANT: every observation read carries this predicate; its one placeholder binds
// the session tenant and leads `metric_where_params` — keep the two in lockstep.
const TENANT_PREDICATE: &str = "insight_tenant_id = ?";

/// The same predicate on one relation's tenant, for queries that join another
/// relation carrying its own `insight_tenant_id`.
pub(crate) fn tenant_predicate_on(alias: &str) -> String {
    format!("{alias}.insight_tenant_id = ?")
}

#[cfg(test)]
pub(crate) fn values_bound_by<'a>(
    sql: &str,
    params: &'a [String],
    predicate: &str,
) -> Vec<&'a str> {
    sql.match_indices(predicate)
        .filter_map(|(at, _)| params.get(sql[..at].matches('?').count()))
        .map(String::as_str)
        .collect()
}

fn metric_where(def: &MetricDefinition) -> String {
    let tenant = TENANT_PREDICATE;
    match &def.spec {
        ComputationSpec::Sum { .. }
        | ComputationSpec::Median { .. }
        | ComputationSpec::Percentile { .. }
        | ComputationSpec::Stddev { .. }
        | ComputationSpec::DistinctCount { .. } => {
            format!(
                "{tenant} AND source_key = ? AND entity_type = ? AND metric_date >= toDate(?) AND metric_date <= toDate(?) AND measure_key = ?"
            )
        }
        ComputationSpec::Ratio { .. } => {
            format!(
                "{tenant} AND source_key = ? AND entity_type = ? AND metric_date >= toDate(?) AND metric_date <= toDate(?) AND measure_key IN (?, ?)"
            )
        }
    }
}

fn ratio_sides_expr(def: &MetricDefinition) -> (String, Vec<String>) {
    let ComputationSpec::Ratio {
        numerator,
        denominator,
        denominator_aggregation,
        missing_numerator,
        ..
    } = &def.spec
    else {
        return (
            ",\n            CAST(NULL AS Nullable(Float64)) AS numerator,\n            CAST(NULL AS Nullable(Float64)) AS denominator"
                .to_owned(),
            Vec::new(),
        );
    };
    let denominator_expr = ratio_denominator_expr_over(
        *denominator_aggregation,
        &format!("{OBS}.value"),
        &format!("({OBS}.entity_id, {OBS}.subject_key)"),
        &format!("{OBS}.measure_key = ? AND {OBS}.value IS NOT NULL"),
        &format!("{OBS}.measure_key = ? AND {OBS}.subject_key IS NOT NULL"),
    );
    // SAFETY: toFloat64 on the denominator. A distinct-count denominator is
    // `uniqExactIf`, whose UInt64 ClickHouse JSON-quotes — the f64 row decoder
    // rejects it. Inside `grouped_value_expr` the division hides that; as an
    // output column of its own it does not. Same wrap the drilldown carries.
    //
    // SAFETY: every column here is qualified with the source alias. The value
    // column of this SELECT is itself named `value`, and an alias outranks a
    // source column throughout the list — so a bare `value` inside these
    // aggregates resolves to the ratio expression and ClickHouse rejects the
    // whole query with ILLEGAL_AGGREGATION. The drilldown qualifies for the
    // same reason.
    let numerator_agg =
        format!("sumIfOrNull({OBS}.value, {OBS}.measure_key = ? AND {OBS}.value IS NOT NULL)");
    let (numerator_sql, params) = match missing_numerator {
        MissingNumerator::Null => (
            numerator_agg,
            vec![
                numerator.measure_key.clone(),
                denominator.measure_key.clone(),
            ],
        ),
        // INVARIANT: the denominator predicate is the first placeholder. A missing
        // numerator is 0 only when that denominator is not 0, matching nullIf.
        MissingNumerator::Zero => (
            format!(
                "if(toFloat64({denominator_expr}) != 0, ifNull({numerator_agg}, 0), {numerator_agg})"
            ),
            vec![
                denominator.measure_key.clone(),
                numerator.measure_key.clone(),
                numerator.measure_key.clone(),
                denominator.measure_key.clone(),
            ],
        ),
    };
    (
        format!(
            ",\n            {numerator_sql} AS numerator,\n            toFloat64({denominator_expr}) AS denominator"
        ),
        params,
    )
}

fn grouped_value_params(def: &MetricDefinition) -> Vec<String> {
    match &def.spec {
        ComputationSpec::Ratio {
            numerator,
            denominator,
            ..
        } => vec![
            numerator.measure_key.clone(),
            denominator.measure_key.clone(),
        ],
        ComputationSpec::Sum { .. }
        | ComputationSpec::Median { .. }
        | ComputationSpec::Percentile { .. }
        | ComputationSpec::Stddev { .. }
        | ComputationSpec::DistinctCount { .. } => Vec::new(),
    }
}

fn metric_where_params(def: &MetricDefinition, req: &ValidatedMetricResultsRequest) -> Vec<String> {
    match &def.spec {
        ComputationSpec::Sum { value }
        | ComputationSpec::Median { value }
        | ComputationSpec::Percentile { value, .. }
        | ComputationSpec::Stddev { value }
        | ComputationSpec::DistinctCount { value } => vec![
            req.tenant_id().to_string(),
            value.source_key.clone(),
            req.entity.entity_type().to_owned(),
            req.from.to_string(),
            req.to.to_string(),
            value.measure_key.clone(),
        ],
        ComputationSpec::Ratio {
            numerator,
            denominator,
            ..
        } => vec![
            req.tenant_id().to_string(),
            numerator.source_key.clone(),
            req.entity.entity_type().to_owned(),
            req.from.to_string(),
            req.to.to_string(),
            numerator.measure_key.clone(),
            denominator.measure_key.clone(),
        ],
    }
}

fn placeholders(count: usize) -> String {
    vec!["?"; count].join(", ")
}

// INVARIANT: the bucket key must be non-nullable — a custom source may
// declare `metric_date` as `Nullable(Date)`, and GROUPING SETS fills the
// totals row's absent key with NULL instead of the default date, which the
// row parser rejects. The date-range predicate has already dropped NULL
// dates, so `assumeNotNull` never sees one.
fn bucket_expr(bucket: QueryBucket) -> &'static str {
    match bucket {
        QueryBucket::Day => "assumeNotNull(metric_date)",
        QueryBucket::Week => "toStartOfWeek(assumeNotNull(metric_date), 1)",
        QueryBucket::Month => "toStartOfMonth(assumeNotNull(metric_date))",
        QueryBucket::Quarter => "toStartOfQuarter(assumeNotNull(metric_date))",
        QueryBucket::Year => "toStartOfYear(assumeNotNull(metric_date))",
    }
}

fn observation_table(source: &ObservationSource) -> String {
    source.render_from_clause()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntityResolution {
    QueryTime,
    Canonical,
}

impl EntityResolution {
    fn of(source: &ObservationSource, entity: &ValidatedEntitySelection) -> Self {
        match (source, entity) {
            (ObservationSource::Custom(_), _)
            | (ObservationSource::Managed(_), ValidatedEntitySelection::Tenant { .. }) => {
                Self::Canonical
            }
            (ObservationSource::Managed(_), ValidatedEntitySelection::Person { .. }) => {
                Self::QueryTime
            }
        }
    }
}

enum PersonScope<'a> {
    Requested(&'a ValidatedMetricResultsRequest),
    CohortMembers(&'a ValidatedMetricResultsRequest),
    TenantWide(&'a ValidatedMetricResultsRequest),
    Unattributed(&'a ValidatedMetricResultsRequest),
}

impl PersonScope<'_> {
    fn request(&self) -> &ValidatedMetricResultsRequest {
        match self {
            Self::Requested(req)
            | Self::CohortMembers(req)
            | Self::TenantWide(req)
            | Self::Unattributed(req) => req,
        }
    }
}

struct ObservationRead {
    from: String,
    resolution: EntityResolution,
}

impl ObservationRead {
    fn entity_scope(
        &self,
        req: &ValidatedMetricResultsRequest,
        params: &mut Vec<String>,
    ) -> String {
        match self.resolution {
            EntityResolution::QueryTime => String::new(),
            EntityResolution::Canonical => match &req.entity {
                ValidatedEntitySelection::Person { .. } => {
                    params.extend(req.entity.entity_ids());
                    format!(
                        "\n          AND entity_id IN ({})",
                        placeholders(req.entity.len())
                    )
                }
                ValidatedEntitySelection::Tenant { .. } => {
                    "\n          AND entity_id = insight_tenant_id".to_owned()
                }
            },
        }
    }
}

pub(crate) fn account_source_uuid_expr(alias: &str) -> String {
    format!("toUUID(UUIDNumToString(sipHash128(coalesce({alias}.account_source_id, ''))))")
}

pub(crate) fn account_id_expr(alias: &str) -> String {
    format!("lower(trimBoth(coalesce({alias}.account_id, '')))")
}

fn resolved_observation_from(
    source: &ObservationSource,
    person_scope: &PersonScope<'_>,
    collapses: &[(&MetricInput, AliasCollapse)],
    scan: ScanScope,
    params: &mut Vec<String>,
) -> ObservationRead {
    let table = observation_table(source);
    let resolution = EntityResolution::of(source, &person_scope.request().entity);
    if resolution == EntityResolution::Canonical {
        return ObservationRead {
            from: table,
            resolution,
        };
    }

    let scan_of = |req: &ValidatedMetricResultsRequest, params: &mut Vec<String>| {
        format!(
            "\n          AND {}",
            scan_window_predicate(req, "obs.metric_date", "\n          ", scan, params)
        )
    };
    let (prune_predicate, resolution_filter) = match person_scope {
        PersonScope::Requested(req) => {
            params.extend(req.entity.entity_ids());
            let date_scope = scan_of(req, params);
            params.extend(req.entity.entity_ids());
            let person_params = placeholders(req.entity.len());
            (
                format!(
                    "((toString(obs.insight_tenant_id), obs.entity_id) IN (SELECT insight_tenant_id, email FROM {PERSON_MAP_RELATION} WHERE person_id IN ({person_params})) \
                      OR coalesce(obs.account_id, '') != ''){date_scope}"
                ),
                format!("resolved_person_id IN ({person_params})"),
            )
        }
        PersonScope::CohortMembers(req) => {
            let date_scope = scan_of(req, params);
            (
                format!(
                    "((toString(obs.insight_tenant_id), obs.entity_id) IN (SELECT insight_tenant_id, email FROM {PERSON_MAP_RELATION} \
                      WHERE toString(person_id) IN (SELECT entity_id FROM cohort)) \
                      OR coalesce(obs.account_id, '') != ''){date_scope}"
                ),
                "resolved_person_id IN (SELECT entity_id FROM cohort)".to_owned(),
            )
        }
        PersonScope::TenantWide(req) => {
            let date_scope =
                scan_window_predicate(req, "obs.metric_date", "\n          ", scan, params);
            (date_scope, "resolved_person_id != ''".to_owned())
        }
        PersonScope::Unattributed(req) => {
            let date_scope =
                scan_window_predicate(req, "obs.metric_date", "\n          ", scan, params);
            (
                date_scope,
                "resolved_person_id = '' AND NOT account_bound".to_owned(),
            )
        }
    };

    // Null-proof under EITHER join_use_nulls setting (queries differ): each
    // match test is non-Nullable via coalesce on a String column, and the
    // joined person_id is read only on its matched branch.
    let resolved = format!(
        r"(
        SELECT
            {columns},
            resolved_person_id AS entity_id
        FROM (
            SELECT
                {qualified},
                multiIf(
                    coalesce(account_map.account_id, '') != '',
                    if(
                        assumeNotNull(account_map.person_id) = toUUID('{EXCLUDED_PERSON_ID}'),
                        '',
                        toString(assumeNotNull(account_map.person_id))
                    ),
                    coalesce(person_map.email, '') != '',
                    toString(assumeNotNull(person_map.person_id)),
                    ''
                ) AS resolved_person_id,
                coalesce(account_map.account_id, '') != '' AS account_bound
            FROM {table} AS obs
            LEFT JOIN {ACCOUNT_ASSIGNMENT_RELATION} AS account_map
                ON account_map.insight_tenant_id = toString(obs.insight_tenant_id)
               AND account_map.source_type = obs.account_source_type
               AND account_map.insight_source_id = {account_source_uuid}
               AND account_map.account_id = {account_id}
            LEFT JOIN {PERSON_MAP_RELATION} AS person_map
                ON person_map.insight_tenant_id = toString(obs.insight_tenant_id)
               AND person_map.email = obs.entity_id
            WHERE {prune_predicate}
        ) AS resolved
        WHERE {resolution_filter}
        )",
        columns = RESOLVED_OBSERVATION_COLUMNS,
        qualified = qualified_resolved_columns("obs"),
        account_source_uuid = account_source_uuid_expr("obs"),
        account_id = account_id_expr("obs"),
    );

    ObservationRead {
        from: collapsed_observation_from(resolved, collapses),
        resolution,
    }
}

/// `insight_tenant_id` is aliased back to its bare name: the identity maps joined beside
/// the relation carry it too, and an unaliased `obs.insight_tenant_id` would surface
/// under its qualified name, which the outer SELECT cannot see.
fn qualified_resolved_columns(alias: &str) -> String {
    RESOLVED_OBSERVATION_COLUMNS
        .split(", ")
        .map(|column| match column {
            "insight_tenant_id" => format!("{alias}.insight_tenant_id AS insight_tenant_id"),
            _ => format!("{alias}.{column}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn collapsed_observation_from(
    resolved: String,
    collapses: &[(&MetricInput, AliasCollapse)],
) -> String {
    let flagged = collapses
        .iter()
        .filter(|(_, collapse)| collapse.needs_pre_collapse())
        .collect::<Vec<_>>();
    if flagged.is_empty() {
        return resolved;
    }

    let mut value_expr = String::from("multiIf(");
    let mut flagged_pairs = Vec::new();
    for (input, collapse) in &flagged {
        let aggregate = collapse.aggregate_fn();
        let source_key = sql_string_literal(&input.source_key);
        let measure_key = sql_string_literal(&input.measure_key);
        let _ = write!(
            value_expr,
            "(source_key, measure_key) = ({source_key}, {measure_key}), {aggregate}(value), "
        );
        flagged_pairs.push(format!("({source_key}, {measure_key})"));
    }
    value_expr.push_str("sum(value))");
    let flagged_set = flagged_pairs.join(", ");

    let group_by = "insight_tenant_id, entity_type, source_key, measure_key, metric_date, entity_id, \
                    dimensions, subject_key";
    format!(
        r"(
        WITH resolved_rows AS {resolved}
        SELECT
            {group_by},
            any(observed_at) AS observed_at,
            {value_expr} AS value
        FROM resolved_rows
        WHERE (source_key, measure_key) IN ({flagged_set})
        GROUP BY {group_by}
        UNION ALL
        SELECT
            {group_by},
            observed_at,
            value
        FROM resolved_rows
        WHERE (source_key, measure_key) NOT IN ({flagged_set})
        )"
    )
}

/// SAFETY: backslash first — it escapes in ClickHouse literals, so handling
/// quotes alone would let `x\\` swallow the closing quote. `?` last: the driver
/// binds by scanning the raw query text with no regard for quoting, so a `?`
/// inside a literal would take a bound parameter and shift every later one.
pub(crate) fn sql_string_literal(value: &str) -> String {
    format!(
        "'{}'",
        value
            .replace('\\', "\\\\")
            .replace('\'', "''")
            .replace('?', "??")
    )
}

fn batch_alias_collapses<'a>(
    defs: &'a [&MetricDefinition],
) -> Vec<(&'a MetricInput, AliasCollapse)> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for def in defs {
        for input in def.spec.inputs() {
            if seen.insert((input.source_key.as_str(), input.measure_key.as_str())) {
                out.push((input, input.alias_collapse));
            }
        }
    }
    out
}

fn cohort_table(source: CohortSource) -> &'static str {
    match source {
        CohortSource::MetricEntityCohortsCurrent => "insight.metric_entity_cohorts_current",
    }
}

pub(crate) fn dimension_aliases(idx: usize) -> (String, String) {
    (format!("dim_{idx}_value"), format!("dim_{idx}_label"))
}

fn dimension_select_group(dimensions: &[String]) -> (String, String) {
    let mut select = String::new();
    let mut groups = Vec::with_capacity(dimensions.len() * 2);
    for (idx, dimension) in dimensions.iter().enumerate() {
        let (value_alias, label_alias) = dimension_aliases(idx);
        let _ = write!(
            select,
            ", {value} AS {value_alias}, {label} AS {label_alias}",
            value = dimension_value_expr(dimension),
            label = dimension_label_expr(dimension)
        );
        groups.push(value_alias);
        groups.push(label_alias);
    }
    (select, groups.join(", "))
}

fn hidden_source_context(dimensions: &[String]) -> (String, String) {
    if !dimensions.iter().any(|dimension| dimension == "repository") {
        return (String::new(), String::new());
    }
    let provider = dimension_value_expr("source");
    let source_id = dimension_value_expr("source_id");
    (
        format!(", {provider} AS link_source_provider, {source_id} AS link_source_id"),
        ", link_source_provider, link_source_id".to_owned(),
    )
}

fn ranking_dimension_select_group(dimensions: &[String]) -> (String, String, String) {
    let mut select = Vec::with_capacity(dimensions.len() * 2);
    let mut group = Vec::with_capacity(dimensions.len());
    let mut order = Vec::with_capacity(dimensions.len());
    for (index, dimension) in dimensions.iter().enumerate() {
        let (value_alias, label_alias) = dimension_aliases(index);
        let value = dimension_value_expr(dimension);
        let label = dimension_label_expr(dimension);
        select.push(format!("{value} AS {value_alias}"));
        select.push(format!(
            "argMax({label}, tuple(metric_date, {label})) AS {label_alias}"
        ));
        group.push(value_alias.clone());
        order.push(value_alias);
    }
    (select.join(", "), group.join(", "), order.join(", "))
}

fn dimension_value_expr(dimension: &str) -> String {
    format!(
        r"
        if(
            indexOf(dimensions.1, '{dimension}') = 0,
            '{UNKNOWN_DIMENSION_VALUE}',
            coalesce(dimensions.2[indexOf(dimensions.1, '{dimension}')], '{UNKNOWN_DIMENSION_VALUE}')
        )
        "
    )
}

fn dimension_label_expr(dimension: &str) -> String {
    format!(
        r"
        if(
            indexOf(dimensions.1, '{dimension}') = 0,
            '{UNKNOWN_DIMENSION_LABEL}',
            coalesce(dimensions.3[indexOf(dimensions.1, '{dimension}')], '{UNKNOWN_DIMENSION_LABEL}')
        )
        "
    )
}

fn optional_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(number)) => number
            .as_u64()
            .ok_or_else(|| serde::de::Error::custom("expected unsigned integer"))
            .map(Some),
        Some(serde_json::Value::String(value)) => value
            .parse::<u64>()
            .map(Some)
            .map_err(serde::de::Error::custom),
        Some(_) => Err(serde::de::Error::custom("expected unsigned integer")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    use crate::domain::metric_results::test_ctx;

    use crate::domain::metric_definitions::definition::ValueTransform;
    use crate::domain::metric_results::batch::{RankedDimension, RankedGroup};
    use crate::domain::metric_results::validation::ValidatedEntitySelection;
    use chrono::NaiveDate;

    use crate::domain::metric_definitions::definition::{
        AliasCollapse, CustomObservationSql, MetricBase, MetricDirection, MetricFormat,
        MetricInput, MetricInputRole, ObservationRelation, ObservationSource,
    };

    fn base(dimensions: Vec<&str>) -> MetricBase {
        MetricBase {
            key: "ai.accepted_lines".to_owned(),
            label: "AI-added lines".to_owned(),
            short_label: None,
            description: None,
            explanation: None,
            entity_type: "person".to_owned(),
            format: MetricFormat::Integer,
            unit: None,
            direction: MetricDirection::HigherIsBetter,
            peer_cohort_key: Some("org_unit".to_owned()),
            allowed_dimensions: dimensions.into_iter().map(str::to_owned).collect(),
        }
    }

    fn input(role: MetricInputRole, measure_key: &str) -> MetricInput {
        MetricInput {
            role,
            observation: ObservationSource::Managed(
                ObservationRelation::parse("ai_metric_observations")
                    .unwrap_or_else(|| panic!("fixture relation must parse")),
            ),
            source_key: "ai_usage".to_owned(),
            measure_key: measure_key.to_owned(),
            alias_collapse: AliasCollapse::Sum,
        }
    }

    fn median_metric() -> MetricDefinition {
        MetricDefinition {
            transform: None,
            base: base(vec!["source"]),
            spec: ComputationSpec::Median {
                value: input(MetricInputRole::Value, "pr_cycle_hours"),
            },
        }
    }

    fn distinct_count_metric() -> MetricDefinition {
        MetricDefinition {
            transform: None,
            base: base(vec!["tool"]),
            spec: ComputationSpec::DistinctCount {
                value: input(MetricInputRole::Value, "active_day"),
            },
        }
    }

    fn percentile_metric() -> MetricDefinition {
        MetricDefinition {
            transform: None,
            base: base(vec!["source"]),
            spec: ComputationSpec::Percentile {
                value: input(MetricInputRole::Value, "pr_cycle_hours"),
                q: 0.75,
            },
        }
    }

    fn sum_metric() -> MetricDefinition {
        MetricDefinition {
            transform: None,
            base: base(vec!["tool"]),
            spec: ComputationSpec::Sum {
                value: input(MetricInputRole::Value, "accepted_lines"),
            },
        }
    }

    fn ratio_metric() -> MetricDefinition {
        MetricDefinition {
            transform: None,
            base: base(vec!["tool"]),
            spec: ComputationSpec::Ratio {
                numerator: input(MetricInputRole::Numerator, "accepted_edit_actions"),
                denominator: input(MetricInputRole::Denominator, "tool_use_offered"),
                scale: 100.0,
                denominator_aggregation: RatioDenominatorAggregation::Sum,
                missing_numerator: MissingNumerator::Null,
            },
        }
    }

    #[test]
    fn ratio_can_count_distinct_denominator_subjects() {
        let mut metric = ratio_metric();
        let ComputationSpec::Ratio {
            denominator_aggregation,
            ..
        } = &mut metric.spec
        else {
            panic!("fixture must be ratio");
        };
        *denominator_aggregation = RatioDenominatorAggregation::DistinctCount;

        let query =
            compile_timeseries_query(&metric, &request(), QueryBucket::Week, &[], &[], None);

        assert!(query.sql.contains(
            "uniqExactIf((entity_id, subject_key), measure_key = ? AND subject_key IS NOT NULL)"
        ));
        assert_eq!(query.params[0], "accepted_edit_actions");
        assert_eq!(query.params[1], "tool_use_offered");
    }

    const TEST_TENANT: uuid::Uuid = uuid::Uuid::from_u128(0x1967);
    const TEST_TENANT_STR: &str = "00000000-0000-0000-0000-000000001967";

    fn tenant_binds(query: &CompiledQuery) -> usize {
        query
            .params
            .iter()
            .filter(|param| param.as_str() == TEST_TENANT_STR)
            .count()
    }

    fn request() -> ValidatedMetricResultsRequest {
        ValidatedMetricResultsRequest {
            ctx: test_ctx(TEST_TENANT),
            entity: ValidatedEntitySelection::Person {
                ids: vec![Uuid::from_u128(0xa), Uuid::from_u128(0xb)],
            },
            from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap_or_default(),
            to: NaiveDate::from_ymd_opt(2026, 1, 31).unwrap_or_default(),
            compare_to: None,
            metrics: Vec::new(),
        }
    }

    #[test]
    fn period_batch_binds_item_params_then_resolution_then_scope_and_pairs() {
        let (sum, ratio) = (sum_metric(), ratio_metric());
        let query = compile_period_batch_query(&[&sum, &ratio], &request(), &[]);
        assert!(query.sql.contains("FROM insight.ai_metric_observations"));
        assert!(
            query
                .sql
                .contains("WHERE insight_tenant_id = ? AND entity_type = ?")
        );
        assert!(query.sql.contains("AS m0"));
        assert!(query.sql.contains("AS m1"));
        assert!(
            query
                .sql
                .contains("sumIfOrNull(value, source_key = ? AND measure_key = ?")
        );
        assert!(query.sql.contains("nullIf"));
        assert!(query.sql.contains("100 *"));
        assert!(
            query
                .sql
                .contains("(source_key, measure_key) IN ((?, ?), (?, ?), (?, ?))")
        );
        assert!(query.sql.contains("GROUP BY entity_id"));
        assert_eq!(
            query.params,
            vec![
                "ai_usage",
                "accepted_lines",
                "ai_usage",
                "accepted_edit_actions",
                "ai_usage",
                "tool_use_offered",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                "2026-01-01",
                "2026-01-31",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                TEST_TENANT_STR,
                "person",
                "2026-01-01",
                "2026-01-31",
                "ai_usage",
                "accepted_edit_actions",
                "ai_usage",
                "accepted_lines",
                "ai_usage",
                "tool_use_offered",
            ]
        );
    }

    fn windowed_request() -> ValidatedMetricResultsRequest {
        let mut req = request();
        req.compare_to = Some(DateWindow {
            from: NaiveDate::from_ymd_opt(2025, 12, 1).unwrap_or_default(),
            to: NaiveDate::from_ymd_opt(2025, 12, 31).unwrap_or_default(),
        });
        req
    }

    #[test]
    fn a_compared_period_batch_scans_each_range_and_scopes_both_columns() {
        let sum = sum_metric();
        let query = compile_period_batch_query(&[&sum], &windowed_request(), &[]);

        assert!(query.sql.contains("AS m0"));
        assert!(query.sql.contains("AS m0_compare"));
        assert!(query.sql.contains(
            "(metric_date >= toDate(?) AND metric_date <= toDate(?)) OR (metric_date >= toDate(?) AND metric_date <= toDate(?))"
        ));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
        assert_eq!(
            query.params,
            vec![
                "ai_usage",
                "accepted_lines",
                "2026-01-01",
                "2026-01-31",
                "ai_usage",
                "accepted_lines",
                "2025-12-01",
                "2025-12-31",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                "2026-01-01",
                "2026-01-31",
                "2025-12-01",
                "2025-12-31",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                TEST_TENANT_STR,
                "person",
                "2026-01-01",
                "2026-01-31",
                "2025-12-01",
                "2025-12-31",
                "ai_usage",
                "accepted_lines",
            ]
        );
    }

    type UnwidenedCase = (
        &'static str,
        fn(&ValidatedMetricResultsRequest) -> CompiledQuery,
    );

    #[test]
    fn only_period_and_breakdown_widen_their_scan_for_a_comparison_window() {
        let sum = sum_metric();
        let mut dimensioned = sum_metric();
        dimensioned.base.allowed_dimensions = vec!["tool".to_owned()];
        let dims = vec!["tool".to_owned()];

        let unchanged: Vec<UnwidenedCase> = vec![
            ("peer (declared cohort)", |req| {
                compile_peer_batch_query(
                    &[&sum_metric()],
                    req,
                    "org_unit",
                    PeerPopulation::DeclaredCohort,
                    &[],
                )
            }),
            ("peer (tenant)", |req| {
                compile_peer_batch_query(
                    &[&sum_metric()],
                    req,
                    "org_unit",
                    PeerPopulation::Tenant,
                    &[],
                )
            }),
            ("timeseries", |req| {
                compile_timeseries_query(&sum_metric(), req, Bucket::Week.into(), &[], &[], None)
            }),
            ("rollup", |req| {
                compile_rollup_query(
                    &sum_metric(),
                    req,
                    std::slice::from_ref(&"tool".to_owned()),
                    &[],
                    None,
                )
            }),
            ("histogram", |req| {
                compile_histogram_query(&median_metric(), req, &[])
            }),
            ("ranking", |req| {
                compile_group_ranking_query(
                    &sum_metric(),
                    req,
                    std::slice::from_ref(&"tool".to_owned()),
                    &[],
                    5,
                )
            }),
        ];
        for (name, compile) in unchanged {
            let plain = compile(&request());
            let compared = compile(&windowed_request());
            assert_eq!(plain.sql, compared.sql, "{name}: SQL must not widen");
            assert_eq!(
                plain.params, compared.params,
                "{name}: bound dates must not widen"
            );
        }

        let period_plain = compile_period_batch_query(&[&sum], &request(), &[]);
        let period_compared = compile_period_batch_query(&[&sum], &windowed_request(), &[]);
        assert_ne!(period_plain.sql, period_compared.sql, "period must widen");

        let breakdown_plain = compile_breakdown_query(&dimensioned, &request(), &dims, &[]);
        let breakdown_compared =
            compile_breakdown_query(&dimensioned, &windowed_request(), &dims, &[]);
        assert_ne!(
            breakdown_plain.sql, breakdown_compared.sql,
            "breakdown must widen"
        );
    }

    #[test]
    fn an_uncompared_batch_keeps_the_single_range_form() {
        let sum = sum_metric();
        let query = compile_period_batch_query(&[&sum], &request(), &[]);

        assert!(
            query
                .sql
                .contains("AND metric_date >= toDate(?) AND metric_date <= toDate(?) AND")
        );
        assert!(!query.sql.contains(" OR ("));
        assert!(!query.sql.contains("AS m0_compare"));
    }

    #[test]
    fn a_ratio_over_windows_scopes_both_halves_of_the_fraction() {
        let ratio = ratio_metric();
        let query = compile_period_batch_query(&[&ratio], &windowed_request(), &[]);

        assert_eq!(query.sql.matches('?').count(), query.params.len());
        assert_eq!(
            query.params,
            vec![
                "ai_usage",
                "accepted_edit_actions",
                "2026-01-01",
                "2026-01-31",
                "ai_usage",
                "tool_use_offered",
                "2026-01-01",
                "2026-01-31",
                "ai_usage",
                "accepted_edit_actions",
                "2025-12-01",
                "2025-12-31",
                "ai_usage",
                "tool_use_offered",
                "2025-12-01",
                "2025-12-31",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                "2026-01-01",
                "2026-01-31",
                "2025-12-01",
                "2025-12-31",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                TEST_TENANT_STR,
                "person",
                "2026-01-01",
                "2026-01-31",
                "2025-12-01",
                "2025-12-31",
                "ai_usage",
                "accepted_edit_actions",
                "ai_usage",
                "tool_use_offered",
            ]
        );
    }

    #[test]
    fn a_compared_breakdown_emits_a_value_and_a_presence_column_per_window() {
        let sum = sum_metric();
        let query = compile_breakdown_query(
            &sum,
            &windowed_request(),
            std::slice::from_ref(&"tool".to_owned()),
            &[],
        );

        assert!(query.sql.contains("AS value"));
        assert!(query.sql.contains("AS value_compare"));
        assert!(query.sql.contains("AS present"));
        assert!(query.sql.contains("AS present_compare"));
        assert_eq!(
            query
                .sql
                .matches("countIf(metric_date >= toDate(?) AND metric_date <= toDate(?)) > 0")
                .count(),
            2,
            "one presence column per window, the primary included"
        );
        assert!(query.sql.contains("AS staged_value"));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
        assert_eq!(
            query.params,
            vec![
                "2026-01-01",
                "2026-01-31",
                "2026-01-01",
                "2026-01-31",
                "2025-12-01",
                "2025-12-31",
                "2025-12-01",
                "2025-12-31",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                "2026-01-01",
                "2026-01-31",
                "2025-12-01",
                "2025-12-31",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                TEST_TENANT_STR,
                "ai_usage",
                "person",
                "2026-01-01",
                "2026-01-31",
                "2025-12-01",
                "2025-12-31",
                "accepted_lines",
            ]
        );
    }

    #[test]
    fn an_uncompared_breakdown_carries_no_presence_column() {
        let sum = sum_metric();
        let query = compile_breakdown_query(
            &sum,
            &request(),
            std::slice::from_ref(&"tool".to_owned()),
            &[],
        );

        assert!(!query.sql.contains("present"));
        assert!(!query.sql.contains("staged_"));
        assert!(!query.sql.contains(" OR ("));
    }

    #[test]
    fn tenant_queries_match_the_entity_to_its_storage_partition() {
        let sum = sum_metric();
        let mut req = request();
        req.entity = ValidatedEntitySelection::Tenant { id: TEST_TENANT };

        let query = compile_period_batch_query(&[&sum], &req, &[]);

        assert!(query.sql.contains("AND entity_id = insight_tenant_id"));
        assert!(!query.params.iter().any(|value| value == "default"));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    const CUSTOM_SQL: &str = "SELECT insight_tenant_id, source_key, entity_type, entity_id, \
        metric_date, measure_key, observed_at, value, subject_key, dimensions FROM joined";

    fn custom_sum_metric() -> MetricDefinition {
        MetricDefinition {
            transform: None,
            base: base(vec!["tool"]),
            spec: ComputationSpec::Sum {
                value: MetricInput {
                    role: MetricInputRole::Value,
                    observation: ObservationSource::Custom(
                        CustomObservationSql::new(CUSTOM_SQL.to_owned()).unwrap_or_else(|reason| {
                            panic!("fixture SQL must pass the gate: {reason}")
                        }),
                    ),
                    source_key: "custom_ai_usage".to_owned(),
                    measure_key: "accepted_lines".to_owned(),
                    alias_collapse: AliasCollapse::Sum,
                },
            },
        }
    }

    #[test]
    fn custom_source_reads_from_the_inline_sql_with_the_tenant_filter_outside() {
        let def = custom_sum_metric();
        let bound = format!("FROM (\n{CUSTOM_SQL}\n)");
        let ts = compile_timeseries_query(&def, &request(), QueryBucket::Day, &[], &[], None);
        assert!(ts.sql.contains(&bound), "{}", ts.sql);
        assert!(!ts.sql.contains("insight.ai_metric_observations"));
        assert!(ts.sql.contains("WHERE insight_tenant_id = ?"));
        assert_eq!(ts.params.first().map(String::as_str), Some(TEST_TENANT_STR));
        assert_eq!(ts.sql.matches('?').count(), ts.params.len());

        let batch = compile_period_batch_query(&[&def], &request(), &[]);
        assert!(batch.sql.contains(&bound));
    }

    #[test]
    fn period_batch_of_one_uses_wide_aliases() {
        let sum = sum_metric();
        let query = compile_period_batch_query(&[&sum], &request(), &[]);
        assert!(query.sql.contains("AS m0"));
        assert!(!query.sql.contains("AS value"));
    }

    #[test]
    fn ratio_item_binds_numerator_source_for_both_halves() {
        let ratio = ratio_metric();
        let query = compile_period_batch_query(&[&ratio], &request(), &[]);
        assert_eq!(
            query.params,
            vec![
                "ai_usage",
                "accepted_edit_actions",
                "ai_usage",
                "tool_use_offered",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                "2026-01-01",
                "2026-01-31",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                TEST_TENANT_STR,
                "person",
                "2026-01-01",
                "2026-01-31",
                "ai_usage",
                "accepted_edit_actions",
                "ai_usage",
                "tool_use_offered",
            ]
        );
    }

    #[test]
    fn tenant_is_bound_from_context_once_per_contract_read() {
        let sum = sum_metric();

        let ts = compile_timeseries_query(&sum, &request(), QueryBucket::Day, &[], &[], None);
        assert!(
            ts.sql.contains("WHERE insight_tenant_id = ?"),
            "timeseries read"
        );
        assert_eq!(tenant_binds(&ts), 1);
        assert_eq!(ts.sql.matches('?').count(), ts.params.len());

        let rank = compile_group_ranking_query(&sum, &request(), &["tool".to_owned()], &[], 5);
        assert!(
            rank.sql.contains("WHERE insight_tenant_id = ?"),
            "ranking read"
        );
        assert_eq!(tenant_binds(&rank), 1);

        let peer = compile_peer_batch_query(
            &[&sum],
            &request(),
            "org_unit",
            PeerPopulation::DeclaredCohort,
            &[],
        );
        assert_eq!(peer.sql.matches("insight_tenant_id = ?").count(), 3);
        assert_eq!(tenant_binds(&peer), 3);
        assert_eq!(peer.sql.matches('?').count(), peer.params.len());
    }

    #[test]
    fn every_compiled_read_binds_the_session_tenant_into_each_tenant_predicate() {
        let (sum, ratio, median) = (sum_metric(), ratio_metric(), median_metric());
        let dimensions = ["tool".to_owned()];
        let limit = resolved_limit(true);
        let reads = [
            (
                "timeseries",
                compile_timeseries_query(&sum, &request(), QueryBucket::Day, &[], &[], None),
            ),
            (
                "capped timeseries",
                compile_timeseries_query(
                    &ratio,
                    &request(),
                    QueryBucket::Week,
                    &dimensions,
                    &[],
                    Some(&limit),
                ),
            ),
            (
                "ranking",
                compile_group_ranking_query(&sum, &request(), &dimensions, &[], 5),
            ),
            (
                "breakdown",
                compile_breakdown_query(&ratio, &request(), &dimensions, &[]),
            ),
            (
                "rollup",
                compile_rollup_query(&sum, &request(), &dimensions, &[], None),
            ),
            (
                "capped rollup",
                compile_rollup_query(&sum, &request(), &dimensions, &[], Some(&limit)),
            ),
            (
                "histogram",
                compile_histogram_query(&median, &request(), &[]),
            ),
            (
                "pooled histogram",
                compile_pooled_histogram_query(&median, &request(), &dimensions, &[]),
            ),
            (
                "period batch",
                compile_period_batch_query(&[&sum, &ratio], &request(), &[]),
            ),
            (
                "compared period batch",
                compile_period_batch_query(&[&sum, &ratio], &windowed_request(), &[]),
            ),
            (
                "cohort peer batch",
                compile_peer_batch_query(
                    &[&sum],
                    &request(),
                    "org_unit",
                    PeerPopulation::DeclaredCohort,
                    &[],
                ),
            ),
            (
                "tenant peer batch",
                compile_peer_batch_query(
                    &[&sum],
                    &request(),
                    "org_unit",
                    PeerPopulation::Tenant,
                    &[],
                ),
            ),
            (
                "report timeseries",
                compile_report_timeseries_query(
                    &sum,
                    &test_ctx(TEST_TENANT),
                    request().entity,
                    request().from,
                    request().to,
                    QueryBucket::Month,
                ),
            ),
        ];

        for (shape, query) in &reads {
            let bound = values_bound_by(&query.sql, &query.params, "insight_tenant_id = ?");
            assert!(!bound.is_empty(), "should filter on the tenant: {shape}");
            assert!(
                bound.iter().all(|value| *value == TEST_TENANT_STR),
                "should bind the session tenant into every tenant predicate: {shape}"
            );
            assert_eq!(
                bound.len(),
                tenant_binds(query),
                "should bind the tenant only into tenant predicates: {shape}"
            );
        }
    }

    #[test]
    fn timeseries_query_buckets_on_a_non_nullable_date() {
        for (bucket, expr) in [
            (QueryBucket::Day, "assumeNotNull(metric_date)"),
            (
                QueryBucket::Week,
                "toStartOfWeek(assumeNotNull(metric_date), 1)",
            ),
            (
                QueryBucket::Month,
                "toStartOfMonth(assumeNotNull(metric_date))",
            ),
            (
                QueryBucket::Quarter,
                "toStartOfQuarter(assumeNotNull(metric_date))",
            ),
            (
                QueryBucket::Year,
                "toStartOfYear(assumeNotNull(metric_date))",
            ),
        ] {
            let query = compile_timeseries_query(&sum_metric(), &request(), bucket, &[], &[], None);
            assert!(
                query
                    .sql
                    .contains(&format!("toString({expr}) AS bucket_start"))
            );
            assert!(query.sql.contains("GROUP BY GROUPING SETS"));
        }
    }

    fn resolved_limit(include_remainder: bool) -> ResolvedGroupLimit {
        ResolvedGroupLimit {
            groups: vec![
                RankedGroup {
                    rank: 1,
                    dimensions: vec![RankedDimension {
                        value: "cursor".to_owned(),
                        label: Some("Cursor".to_owned()),
                    }],
                },
                RankedGroup {
                    rank: 2,
                    dimensions: vec![RankedDimension {
                        value: UNKNOWN_DIMENSION_VALUE.to_owned(),
                        label: Some(UNKNOWN_DIMENSION_LABEL.to_owned()),
                    }],
                },
            ],
            include_remainder,
        }
    }

    #[test]
    fn ranking_query_is_global_transformed_and_deterministic() {
        let mut def = sum_metric();
        def.transform = Some(ValueTransform {
            multiplier: Some(2.0),
            ..ValueTransform::default()
        });
        let query = compile_group_ranking_query(&def, &request(), &["tool".to_owned()], &[], 10);
        assert!(!query.sql.contains("GROUP BY entity_id"));
        assert!(query.sql.contains("2.0 * (value) AS value"));
        assert!(query.sql.contains("WHERE value IS NOT NULL"));
        assert!(query.sql.contains("ORDER BY value DESC, dim_0_value"));
        assert!(query.sql.contains("LIMIT 10"));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn capped_timeseries_freezes_groups_and_aggregates_the_remainder() {
        let dimensions = vec!["tool".to_owned()];
        for def in [
            sum_metric(),
            ratio_metric(),
            median_metric(),
            distinct_count_metric(),
        ] {
            let query = compile_timeseries_query(
                &def,
                &request(),
                QueryBucket::Week,
                &dimensions,
                &[],
                Some(&resolved_limit(true)),
            );
            assert!(query.sql.contains("AS group_rank"));
            assert!(query.sql.contains("GROUP BY GROUPING SETS"));
            assert!(query.sql.contains("(entity_id, group_rank)"));
            assert!(query.sql.contains("toNullable('Other')"));
            assert!(query.sql.contains("group_rank = 0"));
            assert!(!query.sql.contains("WHERE group_rank > 0"));
            assert_eq!(query.sql.matches('?').count(), query.params.len());
            assert!(query.params.windows(4).any(|values| {
                values
                    == [
                        "cursor",
                        UNKNOWN_DIMENSION_VALUE,
                        "Cursor",
                        UNKNOWN_DIMENSION_LABEL,
                    ]
            }));
        }
    }

    #[test]
    fn capped_timeseries_uses_one_aggregation_pipeline_for_points_and_totals() {
        let query = compile_timeseries_query(
            &ratio_metric(),
            &request(),
            QueryBucket::Day,
            &["tool".to_owned()],
            &[],
            Some(&resolved_limit(false)),
        );
        assert_eq!(query.sql.matches("sumIfOrNull(value").count(), 1);
        assert_eq!(query.sql.matches("nullIf(sumIf(value").count(), 1);
        assert_eq!(query.sql.matches("aggregated AS").count(), 1);
        assert!(query.sql.contains("WHERE group_rank > 0"));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn rollup_aggregates_values_and_entity_counts_without_entity_grain() {
        for def in [sum_metric(), ratio_metric(), median_metric()] {
            let query = compile_rollup_query(&def, &request(), &["tool".to_owned()], &[], None);

            assert!(
                query
                    .sql
                    .contains("uniqExact(entity_id) AS contributing_entity_count")
            );
            assert!(query.sql.contains("GROUP BY dim_0_value"));
            assert!(!query.sql.contains("GROUP BY entity_id"));
            assert_eq!(query.sql.matches('?').count(), query.params.len());
        }
    }

    #[test]
    fn unattributed_reads_the_rows_no_person_resolves_tenant_wide() {
        let query = compile_unattributed_query(&sum_metric(), &request(), &[]);

        assert!(
            query
                .sql
                .contains("WHERE resolved_person_id = '' AND NOT account_bound"),
            "only rows resolving to nobody, an excluded binding not among them"
        );
        assert!(!query.sql.contains("GROUP BY"), "one tenant-wide row");
        assert!(
            !query
                .params
                .iter()
                .any(|param| param.ends_with("00000000000a")),
            "the requested people do not scope the reading"
        );
        assert_eq!(tenant_binds(&query), 1);
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn source_presence_reads_any_measure_of_the_source_in_the_primary_window_only() {
        let mut req = request();
        req.compare_to = Some(DateWindow {
            from: NaiveDate::from_ymd_opt(2025, 12, 1).unwrap_or_default(),
            to: NaiveDate::from_ymd_opt(2025, 12, 31).unwrap_or_default(),
        });

        let query = compile_source_presence_query(&ratio_metric(), &req);

        assert_eq!(
            values_bound_by(&query.sql, &query.params, "source_key = ?"),
            vec!["ai_usage"]
        );
        for measure in ["accepted_edit_actions", "tool_use_offered"] {
            assert!(
                !query.params.iter().any(|param| param == measure),
                "a measure scopes the read: {measure}"
            );
        }
        assert!(
            !query
                .params
                .iter()
                .any(|param| param.starts_with("2025-12")),
            "the comparison window scopes the read"
        );
        assert!(query.sql.contains("WHERE resolved_person_id IN (?, ?)"));
        assert!(query.sql.contains("GROUP BY entity_id"));
        assert_eq!(tenant_binds(&query), 1);
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn person_reads_keep_the_excluded_binding_resolving_to_nobody() {
        let query =
            compile_rollup_query(&sum_metric(), &request(), &["tool".to_owned()], &[], None);

        assert!(query.sql.contains("AS account_bound"));
        assert!(query.sql.contains("WHERE resolved_person_id IN (?, ?)"));
    }

    #[test]
    fn capped_rollup_recomputes_values_and_entity_counts_for_remainder() {
        let query = compile_rollup_query(
            &ratio_metric(),
            &request(),
            &["tool".to_owned()],
            &[],
            Some(&resolved_limit(true)),
        );

        assert!(query.sql.contains("AS group_rank"));
        assert!(query.sql.contains("GROUP BY group_rank"));
        assert!(
            query
                .sql
                .contains("uniqExact(entity_id) AS contributing_entity_count")
        );
        assert!(query.sql.contains("toNullable('Other')"));
        assert!(query.sql.contains("ORDER BY group_rank = 0, group_rank"));
        assert_eq!(query.sql.matches("sumIfOrNull(value").count(), 1);
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn empty_ranking_routes_displayed_data_to_the_remainder() {
        let query = compile_timeseries_query(
            &sum_metric(),
            &request(),
            QueryBucket::Day,
            &["tool".to_owned()],
            &[],
            Some(&ResolvedGroupLimit {
                groups: vec![],
                include_remainder: true,
            }),
        );
        assert!(query.sql.contains("toUInt32(0) AS group_rank"));
        assert!(query.sql.contains("toNullable('Other')"));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn dimensioned_query_emits_value_and_label_aliases() {
        let query = compile_breakdown_query(&sum_metric(), &request(), &["tool".to_owned()], &[]);
        assert!(query.sql.contains("AS dim_0_value"));
        assert!(query.sql.contains("AS dim_0_label"));
        assert!(query.sql.contains("indexOf(dimensions.1, 'tool')"));
        assert!(
            query
                .sql
                .contains("GROUP BY entity_id, dim_0_value, dim_0_label")
        );
    }

    #[test]
    fn repository_breakdown_namespaces_hidden_source_context() {
        let query =
            compile_breakdown_query(&sum_metric(), &request(), &["repository".to_owned()], &[]);

        assert!(query.sql.contains("AS link_source_provider"));
        assert!(query.sql.contains("AS link_source_id"));
        assert!(query.sql.contains("link_source_provider, link_source_id"));
        assert!(!query.sql.contains(" AS source_id"));
    }

    #[test]
    fn peer_batch_keeps_cohort_ctes_and_param_order() {
        let sum = sum_metric();
        let query = compile_peer_batch_query(
            &[&sum],
            &request(),
            "org_unit",
            PeerPopulation::DeclaredCohort,
            &[],
        );
        assert!(
            query
                .sql
                .contains("FROM insight.metric_entity_cohorts_current")
        );
        assert_eq!(
            query.params,
            vec![
                TEST_TENANT_STR,
                "person",
                "org_unit",
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                TEST_TENANT_STR,
                "person",
                "org_unit",
                "ai_usage",
                "accepted_lines",
                "2026-01-01",
                "2026-01-31",
                TEST_TENANT_STR,
                "person",
                "2026-01-01",
                "2026-01-31",
                "ai_usage",
                "accepted_lines",
            ]
        );
    }

    #[test]
    fn flat_peer_batch_uses_every_measured_person_as_one_population() {
        let sum = sum_metric();
        let query =
            compile_peer_batch_query(&[&sum], &request(), "org_unit", PeerPopulation::Tenant, &[]);

        assert!(!query.sql.contains("metric_entity_cohorts_current"));
        assert!(query.sql.contains("arrayJoin([?, ?]) AS entity_id"));
        assert!(query.sql.contains("CROSS JOIN population_stats"));
        assert!(!query.sql.contains("ON 1 = 1"));
        assert!(query.sql.contains(
            "groupArrayIf(tuple(peer.entity_id, peer.m0), \
             peer.entity_id IN (SELECT entity_id FROM targets)) AS target_rows"
        ));
        assert!(query.sql.contains(
            "tupleElement(arrayFirst(t -> t.1 = targets.entity_id, \
             population_stats.target_rows), 2) AS m0_target"
        ));
        assert!(
            query
                .sql
                .contains("population_stats.m0_median AS m0_median")
        );
        assert!(
            query
                .sql
                .contains("toUInt64(uniqExactIf(peer.entity_id, peer.m0 IS NOT NULL)) AS m0_n"),
            "an empty observation window still yields the one aggregate row, so n reads 0"
        );
        assert_eq!(query.sql.matches("insight_tenant_id = ?").count(), 1);
        assert_eq!(
            query.params,
            vec![
                "00000000-0000-0000-0000-00000000000a",
                "00000000-0000-0000-0000-00000000000b",
                "ai_usage",
                "accepted_lines",
                "2026-01-01",
                "2026-01-31",
                TEST_TENANT_STR,
                "person",
                "2026-01-01",
                "2026-01-31",
                "ai_usage",
                "accepted_lines",
            ]
        );
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn peer_batches_read_the_observation_window_once() {
        let sum = sum_metric();
        for population in [PeerPopulation::DeclaredCohort, PeerPopulation::Tenant] {
            let query = compile_peer_batch_query(&[&sum], &request(), "org_unit", population, &[]);
            assert_eq!(
                query.sql.matches("entity_values").count(),
                2,
                "one definition and one reference, got:\n{}",
                query.sql
            );
            assert!(
                !query.sql.contains("AS target_values"),
                "the target join re-scans the window; extract from the single peer reference"
            );
        }
    }

    #[test]
    fn peer_batch_never_fabricates_zero_observations() {
        let (sum, ratio) = (sum_metric(), ratio_metric());
        let query = compile_peer_batch_query(
            &[&sum, &ratio],
            &request(),
            "org_unit",
            PeerPopulation::DeclaredCohort,
            &[],
        );
        assert!(query.sql.contains("sumIfOrNull"));
        assert!(!query.sql.contains("coalesce(metric_values"));
        assert!(!query.sql.contains("coalesce(peer."));
        assert!(query.sql.contains("metric_values.m0 AS m0"));
    }

    #[test]
    fn peer_batch_guards_every_percentile_per_item() {
        let (sum, ratio) = (sum_metric(), ratio_metric());
        let query = compile_peer_batch_query(
            &[&sum, &ratio],
            &request(),
            "org_unit",
            PeerPopulation::DeclaredCohort,
            &[],
        );
        for item in 0..2 {
            let guard = format!(
                "uniqExactIf(peer.entity_id, peer.m{item} IS NOT NULL) >= {MIN_PEER_POOL_FOR_DISCLOSURE}"
            );
            assert_eq!(
                query.sql.matches(&guard).count(),
                5,
                "every percentile/min/max must carry the per-item disclosure guard"
            );
            assert!(query.sql.contains(&format!(
                "toUInt64(uniqExactIf(peer.entity_id, peer.m{item} IS NOT NULL)) AS m{item}_n"
            )));
            assert!(query.sql.contains(&format!("AS m{item}_target")));
        }
        for item in 0..2 {
            assert!(query.sql.contains(&format!(
                "quantilesExactIf(0.25, 0.75)(peer.m{item}, peer.m{item} IS NOT NULL)"
            )));
            assert!(query.sql.contains(&format!(
                "quantileExactInclusiveIf(0.5)(peer.m{item}, peer.m{item} IS NOT NULL)"
            )));
        }
        assert!(!query.sql.contains("quantileExactIf(0.25)"));
        assert!(
            !query.sql.contains("quantilesExactIf(0.25, 0.5, 0.75)"),
            "the peer median must not come back as the middle order statistic"
        );
        assert!(
            !query.sql.contains("HAVING"),
            "no collapsing: the cohort relation already arrives at person grain"
        );
        assert!(
            query
                .sql
                .contains("AND cohort_id IN (SELECT cohort_id FROM targets)"),
            "the pool is exactly the target cohorts' membership"
        );
        assert!(query.sql.contains("SETTINGS join_use_nulls = 1"));
        assert!(query.sql.contains("GROUP BY targets.entity_id"));
    }

    #[test]
    fn queries_carry_row_limit() {
        let (sum, ratio) = (sum_metric(), ratio_metric());
        let limit = format!("LIMIT {}", query_row_limit());
        assert!(
            compile_period_batch_query(&[&sum], &request(), &[])
                .sql
                .contains(&limit)
        );
        assert!(
            compile_peer_batch_query(
                &[&ratio],
                &request(),
                "org_unit",
                PeerPopulation::DeclaredCohort,
                &[],
            )
            .sql
            .contains(&limit)
        );
    }

    #[test]
    fn batched_placeholder_count_matches_params() {
        let (sum, median, ratio, distinct, percentile) = (
            sum_metric(),
            median_metric(),
            ratio_metric(),
            distinct_count_metric(),
            percentile_metric(),
        );
        for query in [
            compile_period_batch_query(
                &[&sum, &median, &ratio, &distinct, &percentile],
                &request(),
                &[],
            ),
            compile_peer_batch_query(
                &[&sum, &median, &ratio, &distinct, &percentile],
                &request(),
                "org_unit",
                PeerPopulation::DeclaredCohort,
                &[],
            ),
        ] {
            assert_eq!(query.sql.matches('?').count(), query.params.len());
        }
    }

    #[test]
    fn median_batches_as_a_quantile_ornull_column() {
        for query in [
            compile_period_batch_query(&[&median_metric()], &request(), &[]),
            compile_peer_batch_query(
                &[&median_metric()],
                &request(),
                "org_unit",
                PeerPopulation::DeclaredCohort,
                &[],
            ),
        ] {
            assert!(
                query.sql.contains(
                    "quantileExactInclusiveIfOrNull(0.5)(value, source_key = ? AND measure_key = ?"
                ),
                "median must batch as an OrNull quantile column, interpolating both \
                 middle values on an even sample"
            );
            assert_eq!(query.sql.matches('?').count(), query.params.len());
        }
    }

    #[test]
    fn median_single_views_use_exact_median() {
        let ts = compile_timeseries_query(
            &median_metric(),
            &request(),
            QueryBucket::Week,
            &[],
            &[],
            None,
        );
        assert!(
            ts.sql
                .contains("quantileExactInclusiveIf(0.5)(value, value IS NOT NULL)")
        );
        assert!(ts.sql.contains("GROUP BY GROUPING SETS"));
        let bd = compile_breakdown_query(&median_metric(), &request(), &["source".to_owned()], &[]);
        assert!(
            bd.sql
                .contains("quantileExactInclusiveIf(0.5)(value, value IS NOT NULL)")
        );
    }

    #[test]
    fn percentile_batches_as_a_leveled_quantile_ornull_column() {
        for query in [
            compile_period_batch_query(&[&percentile_metric()], &request(), &[]),
            compile_peer_batch_query(
                &[&percentile_metric()],
                &request(),
                "org_unit",
                PeerPopulation::DeclaredCohort,
                &[],
            ),
        ] {
            assert!(
                query.sql.contains(
                    "quantileExactIfOrNull(0.75)(value, source_key = ? AND measure_key = ?"
                ),
                "percentile must batch as an OrNull quantile column at its level"
            );
            assert_eq!(query.sql.matches('?').count(), query.params.len());
        }
    }

    #[test]
    fn percentile_single_views_and_histogram_use_the_declared_level() {
        let ts = compile_timeseries_query(
            &percentile_metric(),
            &request(),
            QueryBucket::Week,
            &[],
            &[],
            None,
        );
        assert!(
            ts.sql
                .contains("quantileExactIf(0.75)(value, value IS NOT NULL)")
        );
        let bd = compile_breakdown_query(
            &percentile_metric(),
            &request(),
            &["source".to_owned()],
            &[],
        );
        assert!(
            bd.sql
                .contains("quantileExactIf(0.75)(value, value IS NOT NULL)")
        );
        let hist = compile_histogram_query(&percentile_metric(), &request(), &[]);
        assert_eq!(hist.sql.matches('?').count(), hist.params.len());
    }

    #[test]
    fn distinct_count_batches_as_a_uniq_ornull_column() {
        for query in [
            compile_period_batch_query(&[&distinct_count_metric()], &request(), &[]),
            compile_peer_batch_query(
                &[&distinct_count_metric()],
                &request(),
                "org_unit",
                PeerPopulation::DeclaredCohort,
                &[],
            ),
        ] {
            assert!(
                query
                    .sql
                    .contains("uniqExactIfOrNull(subject_key, source_key = ? AND measure_key = ?"),
                "distinct count must batch as an OrNull uniqExact column over subject_key"
            );
            assert_eq!(query.sql.matches('?').count(), query.params.len());
        }
    }

    #[test]
    fn ratio_numerator_never_fabricates_zero() {
        let batched = compile_period_batch_query(&[&ratio_metric()], &request(), &[]);
        let ts = compile_timeseries_query(
            &ratio_metric(),
            &request(),
            QueryBucket::Week,
            &[],
            &[],
            None,
        );
        let bd = compile_breakdown_query(&ratio_metric(), &request(), &["tool".to_owned()], &[]);
        assert!(
            batched
                .sql
                .contains("100 * sumIfOrNull(value, source_key = ?")
        );
        for query in [&ts, &bd] {
            assert!(
                query
                    .sql
                    .contains("100 * sumIfOrNull(value, measure_key = ?")
            );
            assert!(query.sql.contains("nullIf(sumIf(value, measure_key = ?"));
        }
    }

    fn ratio_with_zero_missing_numerator() -> MetricDefinition {
        let mut metric = ratio_metric();
        let ComputationSpec::Ratio {
            missing_numerator, ..
        } = &mut metric.spec
        else {
            panic!("fixture must be a ratio");
        };
        *missing_numerator = MissingNumerator::Zero;
        metric
    }

    #[test]
    fn a_zero_missing_numerator_is_zero_only_when_the_denominator_has_rows() {
        let metric = ratio_with_zero_missing_numerator();
        let batched = compile_period_batch_query(&[&metric], &request(), &[]);
        let peer = compile_peer_batch_query(
            &[&metric],
            &request(),
            "org_unit",
            PeerPopulation::DeclaredCohort,
            &[],
        );
        let ts = compile_timeseries_query(&metric, &request(), QueryBucket::Week, &[], &[], None);
        let within = compile_breakdown_query(&metric, &request(), &["tool".to_owned()], &[]);
        for query in [&batched, &peer] {
            assert!(
                query
                    .sql
                    .contains("100 * ifNull(sumIfOrNull(value, source_key = ?"),
                "period and peer views turn a missing numerator into 0"
            );
            assert!(query.sql.contains("/ nullIf("));
            assert_eq!(query.sql.matches('?').count(), query.params.len());
        }
        for query in [&ts, &within] {
            assert!(
                query
                    .sql
                    .contains("100 * ifNull(sumIfOrNull(value, measure_key = ?"),
                "timeseries and breakdown views turn a missing numerator into 0"
            );
            assert!(query.sql.contains("/ nullIf("));
            assert_eq!(query.sql.matches('?').count(), query.params.len());
        }
        assert!(
            ts.sql.contains(
                "if(toFloat64(sumIf(obs_src.value, obs_src.measure_key = ? AND obs_src.value IS NOT NULL)) != 0, ifNull(sumIfOrNull(obs_src.value, obs_src.measure_key = ? AND obs_src.value IS NOT NULL), 0), sumIfOrNull(obs_src.value, obs_src.measure_key = ? AND obs_src.value IS NOT NULL)) AS numerator"
            ),
            "the numerator column is 0 only when the denominator has rows"
        );
    }

    fn reopen_rate_from_the_seed() -> MetricDefinition {
        use crate::domain::metric_definitions::builtin::{SeedComputation, builtin_metrics};

        let seed = builtin_metrics()
            .iter()
            .find(|metric| metric.metric_key == "tasks.reopen_rate")
            .unwrap_or_else(|| panic!("tasks.reopen_rate must be in the registry"));
        let SeedComputation::Ratio {
            scale,
            denominator_aggregation,
            missing_numerator,
        } = seed.computation
        else {
            panic!("tasks.reopen_rate must be a ratio");
        };
        let numerator = seed
            .inputs
            .iter()
            .find(|item| item.input_role == MetricInputRole::Numerator)
            .unwrap_or_else(|| panic!("the seed names a numerator"));
        let denominator = seed
            .inputs
            .iter()
            .find(|item| item.input_role == MetricInputRole::Denominator)
            .unwrap_or_else(|| panic!("the seed names a denominator"));
        let dimensions: Vec<&str> = seed.dimensions.iter().map(String::as_str).collect();
        MetricDefinition {
            transform: seed.transform,
            base: base(dimensions),
            spec: ComputationSpec::Ratio {
                numerator: input(MetricInputRole::Numerator, &numerator.measure_key),
                denominator: input(MetricInputRole::Denominator, &denominator.measure_key),
                scale,
                denominator_aggregation,
                missing_numerator,
            },
        }
    }

    #[test]
    fn reopen_rate_registry_value_reaches_the_compiled_query() {
        let metric = reopen_rate_from_the_seed();
        let ComputationSpec::Ratio {
            missing_numerator,
            numerator,
            denominator,
            ..
        } = &metric.spec
        else {
            panic!("the seed must compile as a ratio");
        };
        assert_eq!(*missing_numerator, MissingNumerator::Zero);
        let query = compile_period_batch_query(&[&metric], &request(), &[]);
        assert!(query.sql.contains("ifNull(sumIfOrNull"));
        assert!(
            !query.sql.contains("100 * sumIfOrNull"),
            "the registry value must change the compiled ratio"
        );
        assert!(
            query.params.contains(&numerator.measure_key),
            "the seed numerator must reach the query"
        );
        assert!(
            query.params.contains(&denominator.measure_key),
            "the seed denominator must reach the query"
        );
    }

    #[test]
    fn distinct_count_single_views_count_distinct_subject_key() {
        let ts = compile_timeseries_query(
            &distinct_count_metric(),
            &request(),
            QueryBucket::Week,
            &[],
            &[],
            None,
        );
        assert!(
            ts.sql
                .contains("uniqExactIf(subject_key, subject_key IS NOT NULL)")
        );
        assert!(ts.sql.contains("GROUP BY GROUPING SETS"));
        let bd = compile_breakdown_query(
            &distinct_count_metric(),
            &request(),
            &["tool".to_owned()],
            &[],
        );
        assert!(
            bd.sql
                .contains("uniqExactIf(subject_key, subject_key IS NOT NULL)")
        );
    }

    #[test]
    fn histogram_query_bins_deterministically_from_entity_bounds() {
        let query = compile_histogram_query(&median_metric(), &request(), &[]);
        assert!(
            query
                .sql
                .contains("min(event_value) OVER (PARTITION BY entity_id) AS entity_lo")
        );
        assert!(
            query
                .sql
                .contains("max(event_value) OVER (PARTITION BY entity_id) AS entity_hi")
        );
        assert!(query.sql.contains("least(9,"));
        assert!(query.sql.contains("* 10 /"));
        assert!(query.sql.contains("GROUP BY entity_id, bin_idx"));
        assert!(query.sql.contains("events.entity_hi = events.entity_lo"));
        assert_eq!(query.sql.matches("JOIN").count(), 2);
        assert!(query.sql.contains("JOIN identity.account_assignment"));
        assert!(query.sql.contains("JOIN identity.person_map"));
        assert!(!query.sql.contains("histogram("));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn pooled_histogram_query_bins_per_dimension_tuple_without_entity_grain() {
        let query = compile_pooled_histogram_query(
            &percentile_metric(),
            &request(),
            &["source".to_owned()],
            &[],
        );
        assert!(
            query
                .sql
                .contains("min(event_value) OVER (PARTITION BY dim_0_value, dim_0_label)")
        );
        assert!(
            query
                .sql
                .contains("max(event_value) OVER (PARTITION BY dim_0_value, dim_0_label)")
        );
        assert!(
            query
                .sql
                .contains("GROUP BY dim_0_value, dim_0_label, bin_idx")
        );
        assert!(!query.sql.contains("PARTITION BY entity_id"));
        assert!(query.sql.contains("JOIN identity.account_assignment"));
        assert!(query.sql.contains("JOIN identity.person_map"));
        assert!(query.sql.contains("least(9,"));
        assert!(query.sql.contains("* 10 /"));
        assert!(!query.sql.contains("histogram("));
        assert!(query.sql.contains(&format!("LIMIT {}", query_row_limit())));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn transform_wraps_every_query_shape() {
        let mut def = ratio_metric();
        def.transform = Some(ValueTransform {
            clamp_max: Some(100.0),
            ..ValueTransform::default()
        });
        let ts = compile_timeseries_query(&def, &request(), QueryBucket::Day, &[], &[], None);
        let bd = compile_breakdown_query(&def, &request(), &[], &[]);
        for query in [&ts, &bd] {
            assert!(
                query
                    .sql
                    .contains("if((value) IS NULL, NULL, least(100.0, value)) AS value"),
                "transform must re-project the value alias: {}",
                query.sql
            );
            assert_eq!(query.sql.matches('?').count(), query.params.len());
        }
        let mut median = median_metric();
        median.transform = Some(ValueTransform {
            clamp_max: Some(100.0),
            ..ValueTransform::default()
        });
        let hist = compile_histogram_query(&median, &request(), &[]);
        assert!(
            hist.sql
                .contains("if((value) IS NULL, NULL, least(100.0, value))")
                && hist.sql.contains("AS event_value"),
            "histogram must transform into a distinct event_value alias: {}",
            hist.sql
        );
        assert!(
            hist.sql.contains("min(event_value) OVER")
                && hist.sql.contains("max(event_value) OVER"),
            "histogram lo/hi must derive from the transformed alias: {}",
            hist.sql
        );
        assert_eq!(hist.sql.matches('?').count(), hist.params.len());
        let pooled =
            compile_pooled_histogram_query(&median, &request(), &["source".to_owned()], &[]);
        assert!(
            pooled
                .sql
                .contains("if((value) IS NULL, NULL, least(100.0, value))")
                && pooled.sql.contains("AS event_value"),
            "pooled histogram must transform into the event_value alias: {}",
            pooled.sql
        );
        assert_eq!(pooled.sql.matches('?').count(), pooled.params.len());
        let period = compile_period_batch_query(&[&def], &request(), &[]);
        assert!(
            period
                .sql
                .contains("if((m0) IS NULL, NULL, least(100.0, m0))"),
            "batch transform must wrap the item alias: {}",
            period.sql
        );
        assert_eq!(period.sql.matches('?').count(), period.params.len());
        let peer = compile_peer_batch_query(
            &[&def],
            &request(),
            "org_unit",
            PeerPopulation::DeclaredCohort,
            &[],
        );
        assert!(
            peer.sql.contains("if((metric_values.m0) IS NULL, NULL,"),
            "peer carry must transform before percentiles: {}",
            peer.sql
        );
        assert_eq!(peer.sql.matches('?').count(), peer.params.len());
    }

    fn flagged_input(
        role: MetricInputRole,
        measure_key: &str,
        collapse: AliasCollapse,
    ) -> MetricInput {
        MetricInput {
            alias_collapse: collapse,
            ..input(role, measure_key)
        }
    }

    fn flag_sum_metric() -> MetricDefinition {
        MetricDefinition {
            transform: None,
            base: base(vec!["tool"]),
            spec: ComputationSpec::Sum {
                value: flagged_input(MetricInputRole::Value, "active_day", AliasCollapse::Max),
            },
        }
    }

    fn inverse_flag_sum_metric() -> MetricDefinition {
        MetricDefinition {
            transform: None,
            base: base(vec!["tool"]),
            spec: ComputationSpec::Sum {
                value: flagged_input(
                    MetricInputRole::Value,
                    "meeting_free_day",
                    AliasCollapse::Min,
                ),
            },
        }
    }

    fn flag_ratio_metric() -> MetricDefinition {
        MetricDefinition {
            transform: None,
            base: base(vec!["tool"]),
            spec: ComputationSpec::Ratio {
                numerator: input(MetricInputRole::Numerator, "accepted_lines"),
                denominator: flagged_input(
                    MetricInputRole::Denominator,
                    "active_day",
                    AliasCollapse::Max,
                ),
                scale: 1.0,
                denominator_aggregation: RatioDenominatorAggregation::Sum,
                missing_numerator: MissingNumerator::Null,
            },
        }
    }

    #[test]
    fn an_observation_resolves_only_through_its_own_tenants_identity_maps() {
        let query = compile_period_batch_query(&[&sum_metric()], &request(), &[]);
        let sql = query.sql.split_whitespace().collect::<Vec<_>>().join(" ");

        for map in ["account_map", "person_map"] {
            let opened = sql.matches(&format!("AS {map} ON")).count();
            let scoped = sql
                .matches(&format!(
                    "AS {map} ON {map}.insight_tenant_id = toString(obs.insight_tenant_id)"
                ))
                .count();
            assert!(opened > 0, "should join {map}");
            assert_eq!(
                opened, scoped,
                "every {map} join should match on the observation tenant"
            );
        }
        assert!(
            sql.contains("(toString(obs.insight_tenant_id), obs.entity_id) IN (SELECT insight_tenant_id, email FROM identity.person_map"),
            "the prune should keep only addresses the observation's own tenant maps"
        );
    }

    #[test]
    fn a_person_read_resolves_through_the_live_map_and_groups_by_the_person() {
        let query = compile_period_batch_query(&[&sum_metric()], &request(), &[]);

        assert!(
            query
                .sql
                .contains("LEFT JOIN identity.account_assignment AS account_map")
        );
        assert!(
            query
                .sql
                .contains("LEFT JOIN identity.person_map AS person_map")
        );
        assert!(
            query
                .sql
                .contains("ON person_map.insight_tenant_id = toString(obs.insight_tenant_id)")
        );
        assert!(query.sql.contains("AND person_map.email = obs.entity_id"));
        assert!(
            query
                .sql
                .contains("obs.insight_tenant_id AS insight_tenant_id")
        );
        assert!(
            query
                .sql
                .contains("ON account_map.insight_tenant_id = toString(obs.insight_tenant_id)")
        );
        assert!(
            query.sql.contains(
                "((toString(obs.insight_tenant_id), obs.entity_id) IN (SELECT insight_tenant_id, email FROM identity.person_map WHERE person_id IN (?, ?)) OR coalesce(obs.account_id, '') != '')"
            ),
            "the prune keeps the requested people's email parts plus every account-carrying row"
        );
        assert!(
            query.sql.contains("WHERE resolved_person_id IN (?, ?)"),
            "the resolved filter is exact, whatever the prune let through"
        );
        assert!(query.sql.contains("resolved_person_id AS entity_id"));
        assert!(query.sql.contains("GROUP BY entity_id"));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn an_account_binding_wins_over_the_email_and_an_excluded_one_terminates() {
        let query = compile_period_batch_query(&[&sum_metric()], &request(), &[]);

        assert!(
            query
                .sql
                .contains("coalesce(account_map.account_id, '') != ''"),
            "the account arm is decided before the email arm"
        );
        assert!(
            query
                .sql
                .contains("= toUUID('ffffffff-ffff-ffff-ffff-ffffffffffff')"),
            "an account bound to the excluded person resolves to nobody"
        );
        assert!(
            query
                .sql
                .contains("sipHash128(coalesce(obs.account_source_id, ''))"),
            "the binding key uses identity's minted source id form"
        );
        assert!(
            query
                .sql
                .contains("account_map.account_id = lower(trimBoth(coalesce(obs.account_id, '')))"),
            "the fact side meets the map's lowered account id"
        );
    }

    #[test]
    fn a_custom_source_is_never_resolved_at_query_time() {
        let query = compile_period_batch_query(&[&custom_sum_metric()], &request(), &[]);

        assert!(!query.sql.contains("person_map"));
        assert!(query.sql.contains("AND entity_id IN (?, ?)"));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn a_flag_measure_collapses_per_person_day_before_the_outer_sum() {
        let query = compile_period_batch_query(&[&flag_sum_metric()], &request(), &[]);

        assert!(query.sql.contains("max(value)"), "flag collapses with max");
        assert!(
            query.sql.contains(
                "GROUP BY insight_tenant_id, entity_type, source_key, measure_key, metric_date, entity_id, dimensions, subject_key"
            ),
            "collapse groups at the relation's own grain with the person in place of the identity"
        );
        assert!(
            query.sql.contains("sumIfOrNull(value"),
            "the outer aggregate still sums the collapsed days"
        );
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn an_inverse_flag_measure_collapses_with_min() {
        let query = compile_period_batch_query(&[&inverse_flag_sum_metric()], &request(), &[]);

        assert!(query.sql.contains("min(value)"));
        assert!(!query.sql.contains("max(value)"));
    }

    #[test]
    fn only_the_flagged_half_of_a_ratio_collapses() {
        let query = compile_period_batch_query(&[&flag_ratio_metric()], &request(), &[]);

        assert!(
            query
                .sql
                .contains("(source_key, measure_key) = ('ai_usage', 'active_day'), max(value)")
        );
        assert!(
            query.sql.contains("sum(value))"),
            "the multiIf falls through to sum for every unflagged measure"
        );
    }

    #[test]
    fn an_unflagged_read_has_no_collapse_stage() {
        for def in [sum_metric(), median_metric(), distinct_count_metric()] {
            let query = compile_period_batch_query(&[&def], &request(), &[]);
            assert!(
                !query.sql.contains("WITH resolved_rows AS"),
                "{} should not collapse",
                def.key()
            );
        }
    }

    #[test]
    fn a_peer_read_resolves_the_whole_cohort_not_only_the_targets() {
        let query = compile_peer_batch_query(
            &[&sum_metric()],
            &request(),
            "org_unit",
            PeerPopulation::DeclaredCohort,
            &[],
        );

        assert!(
            query
                .sql
                .contains("WHERE toString(person_id) IN (SELECT entity_id FROM cohort)"),
            "the map is scoped to cohort membership"
        );
        assert!(
            query.sql.contains("AND entity_id IN (?, ?)"),
            "targets still filter person ids against the person-grain cohort relation"
        );
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn a_flagged_neighbor_never_collapses_a_medians_event_rows() {
        let query =
            compile_period_batch_query(&[&flag_sum_metric(), &median_metric()], &request(), &[]);

        assert!(
            query
                .sql
                .contains("WHERE (source_key, measure_key) IN (('ai_usage', 'active_day'))"),
            "only the flagged pairs enter the grouped branch"
        );
        assert!(
            query
                .sql
                .contains("WHERE (source_key, measure_key) NOT IN (('ai_usage', 'active_day'))"),
            "every other measure's rows pass through ungrouped"
        );
        assert!(query.sql.contains("UNION ALL"));
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }
}
