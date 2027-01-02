use std::collections::BTreeMap;
use std::collections::HashMap;

use serde::Deserialize;
use serde_json::json;
use toolkit_canonical_errors::CanonicalError;

use crate::domain::metric_definitions::MetricDefinition;

use super::compiler::{
    CompiledQuery, PeerQueryRow, PeriodQueryRow, compile_breakdown_query,
    compile_group_ranking_query, compile_histogram_query, compile_peer_batch_query,
    compile_period_batch_query, compile_pooled_histogram_query, compile_rollup_query,
    compile_source_presence_query, compile_timeseries_query, compile_unattributed_query,
};
use super::failure::ViewAbsence;
use super::validation::{
    ValidatedDimensionFilter, ValidatedGroupLimit, ValidatedMetricRequest,
    ValidatedMetricResultsRequest, ValidatedMetricView,
};
use super::view::Bucket;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerPopulation {
    DeclaredCohort,
    Tenant,
}

#[derive(Debug)]
pub struct BatchItem {
    pub metric_index: usize,
    pub view_index: usize,
    pub def: MetricDefinition,
}

#[derive(Debug)]
pub enum UnbatchedView {
    Timeseries {
        bucket: Bucket,
        dimensions: Vec<String>,
    },
    Breakdown {
        dimensions: Vec<String>,
    },
    Rollup {
        dimensions: Vec<String>,
    },
    Histogram,
    PooledHistogram {
        dimensions: Vec<String>,
    },
    Unattributed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedDimension {
    pub value: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedGroup {
    pub rank: u32,
    pub dimensions: Vec<RankedDimension>,
}

#[derive(Debug, Clone)]
pub struct ResolvedGroupLimit {
    pub groups: Vec<RankedGroup>,
    pub include_remainder: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RankingPolicyKey {
    pub rank_metric_key: String,
    pub dimensions: Vec<String>,
    pub filters: Vec<ValidatedDimensionFilter>,
    pub count: usize,
}

#[derive(Debug)]
pub struct PlannedRanking {
    pub key: RankingPolicyKey,
    pub dimensions: Vec<String>,
    pub query: CompiledQuery,
}

#[derive(Debug, Default)]
pub struct RankingResults {
    pub groups: BTreeMap<RankingPolicyKey, Vec<RankedGroup>>,
    pub absences: BTreeMap<RankingPolicyKey, ViewAbsence>,
}

#[derive(Debug)]
pub enum PlannedQuery {
    PeriodBatch {
        items: Vec<BatchItem>,
        query: CompiledQuery,
    },
    PeerBatch {
        items: Vec<BatchItem>,
        query: CompiledQuery,
    },
    SourcePresenceBatch {
        items: Vec<BatchItem>,
        query: CompiledQuery,
    },
    Single {
        metric_index: usize,
        view_index: usize,
        def: Box<MetricDefinition>,
        view: UnbatchedView,
        query: CompiledQuery,
    },
    Unanswered {
        metric_index: usize,
        view_index: usize,
        absence: ViewAbsence,
    },
}

pub fn plan_rankings(req: &ValidatedMetricResultsRequest) -> Vec<PlannedRanking> {
    let mut policies = BTreeMap::new();
    for metric in &req.metrics {
        for view in &metric.views {
            let (ValidatedMetricView::Timeseries {
                dimensions,
                group_limit: Some(limit),
                ..
            }
            | ValidatedMetricView::Rollup {
                dimensions,
                group_limit: Some(limit),
            }) = view
            else {
                continue;
            };
            let key = ranking_policy_key(limit, dimensions, &metric.filters);
            policies.entry(key).or_insert_with(|| {
                compile_group_ranking_query(
                    &limit.rank_by,
                    req,
                    dimensions,
                    &metric.filters,
                    limit.count,
                )
            });
        }
    }
    policies
        .into_iter()
        .map(|(key, query)| PlannedRanking {
            dimensions: key.dimensions.clone(),
            key,
            query,
        })
        .collect()
}

fn plan_histogram(
    req: &ValidatedMetricResultsRequest,
    metric: &ValidatedMetricRequest,
    (metric_index, view_index): (usize, usize),
    dimensions: &[String],
) -> PlannedQuery {
    let (view, query) = if dimensions.is_empty() {
        (
            UnbatchedView::Histogram,
            compile_histogram_query(&metric.def, req, &metric.filters),
        )
    } else {
        (
            UnbatchedView::PooledHistogram {
                dimensions: dimensions.to_vec(),
            },
            compile_pooled_histogram_query(&metric.def, req, dimensions, &metric.filters),
        )
    };
    PlannedQuery::Single {
        metric_index,
        view_index,
        def: Box::new(metric.def.clone()),
        view,
        query,
    }
}

pub fn plan_queries(
    req: &ValidatedMetricResultsRequest,
    rankings: &RankingResults,
    peer_population: PeerPopulation,
) -> Result<Vec<PlannedQuery>, CanonicalError> {
    let mut period_groups: BTreeMap<(String, Vec<ValidatedDimensionFilter>), Vec<BatchItem>> =
        BTreeMap::new();
    let mut peer_groups: BTreeMap<(String, String, Vec<ValidatedDimensionFilter>), Vec<BatchItem>> =
        BTreeMap::new();
    let mut singles = Vec::new();

    for (metric_index, metric) in req.metrics.iter().enumerate() {
        for (view_index, view) in metric.views.iter().enumerate() {
            let item = || BatchItem {
                metric_index,
                view_index,
                def: metric.def.clone(),
            };
            match view {
                ValidatedMetricView::Period => {
                    period_groups
                        .entry((
                            metric.def.observation_source().source_ref().to_owned(),
                            metric.filters.clone(),
                        ))
                        .or_default()
                        .push(item());
                }
                ValidatedMetricView::Peer { cohort_key } => {
                    peer_groups
                        .entry((
                            metric.def.observation_source().source_ref().to_owned(),
                            cohort_key.clone(),
                            metric.filters.clone(),
                        ))
                        .or_default()
                        .push(item());
                }
                ValidatedMetricView::Timeseries { .. } => {
                    singles.push(plan_timeseries(
                        req,
                        rankings,
                        metric,
                        (metric_index, view_index),
                        view,
                    )?);
                }
                ValidatedMetricView::Breakdown { dimensions } => {
                    singles.push(PlannedQuery::Single {
                        metric_index,
                        view_index,
                        def: Box::new(metric.def.clone()),
                        view: UnbatchedView::Breakdown {
                            dimensions: dimensions.clone(),
                        },
                        query: compile_breakdown_query(
                            &metric.def,
                            req,
                            dimensions,
                            &metric.filters,
                        ),
                    });
                }
                ValidatedMetricView::Rollup { .. } => {
                    singles.push(plan_rollup(
                        req,
                        rankings,
                        metric,
                        (metric_index, view_index),
                        view,
                    )?);
                }
                ValidatedMetricView::Histogram { dimensions } => {
                    singles.push(plan_histogram(
                        req,
                        metric,
                        (metric_index, view_index),
                        dimensions,
                    ));
                }
                ValidatedMetricView::SourcePresence => {}
                ValidatedMetricView::Unattributed => {
                    singles.push(PlannedQuery::Single {
                        metric_index,
                        view_index,
                        def: Box::new(metric.def.clone()),
                        view: UnbatchedView::Unattributed,
                        query: compile_unattributed_query(&metric.def, req, &metric.filters),
                    });
                }
            }
        }
    }

    let mut planned = plan_source_presence(req);
    for ((_, filters), items) in period_groups {
        let defs: Vec<&MetricDefinition> = items.iter().map(|item| &item.def).collect();
        let query = compile_period_batch_query(&defs, req, &filters);
        planned.push(PlannedQuery::PeriodBatch { items, query });
    }
    for ((_, cohort_key, filters), items) in peer_groups {
        let defs: Vec<&MetricDefinition> = items.iter().map(|item| &item.def).collect();
        let query = compile_peer_batch_query(&defs, req, &cohort_key, peer_population, &filters);
        planned.push(PlannedQuery::PeerBatch { items, query });
    }
    planned.extend(singles);
    Ok(planned)
}

fn plan_source_presence(req: &ValidatedMetricResultsRequest) -> Vec<PlannedQuery> {
    let mut groups: BTreeMap<(&str, &str), Vec<BatchItem>> = BTreeMap::new();
    for (metric_index, metric) in req.metrics.iter().enumerate() {
        for (view_index, view) in metric.views.iter().enumerate() {
            if !matches!(view, ValidatedMetricView::SourcePresence) {
                continue;
            }
            groups
                .entry((
                    metric.def.observation_source().source_ref(),
                    metric.def.source_key(),
                ))
                .or_default()
                .push(BatchItem {
                    metric_index,
                    view_index,
                    def: metric.def.clone(),
                });
        }
    }
    groups
        .into_values()
        .filter_map(|items| {
            let query = compile_source_presence_query(&items.first()?.def, req);
            Some(PlannedQuery::SourcePresenceBatch { items, query })
        })
        .collect()
}

fn plan_rollup(
    req: &ValidatedMetricResultsRequest,
    rankings: &RankingResults,
    metric: &ValidatedMetricRequest,
    indexes: (usize, usize),
    view: &ValidatedMetricView,
) -> Result<PlannedQuery, CanonicalError> {
    let ValidatedMetricView::Rollup {
        dimensions,
        group_limit,
    } = view
    else {
        unreachable!("plan_rollup requires a rollup view")
    };
    let resolved =
        match resolve_group_limit(group_limit.as_ref(), dimensions, &metric.filters, rankings)? {
            GroupLimitResolution::Ready(resolved) => resolved,
            GroupLimitResolution::Unanswered(absence) => {
                return Ok(PlannedQuery::Unanswered {
                    metric_index: indexes.0,
                    view_index: indexes.1,
                    absence,
                });
            }
        };

    Ok(PlannedQuery::Single {
        metric_index: indexes.0,
        view_index: indexes.1,
        def: Box::new(metric.def.clone()),
        view: UnbatchedView::Rollup {
            dimensions: dimensions.clone(),
        },
        query: compile_rollup_query(
            &metric.def,
            req,
            dimensions,
            &metric.filters,
            resolved.as_ref(),
        ),
    })
}

fn plan_timeseries(
    req: &ValidatedMetricResultsRequest,
    rankings: &RankingResults,
    metric: &ValidatedMetricRequest,
    indexes: (usize, usize),
    view: &ValidatedMetricView,
) -> Result<PlannedQuery, CanonicalError> {
    let ValidatedMetricView::Timeseries {
        bucket,
        dimensions,
        group_limit,
    } = view
    else {
        unreachable!("plan_timeseries requires a timeseries view")
    };
    let resolved =
        match resolve_group_limit(group_limit.as_ref(), dimensions, &metric.filters, rankings)? {
            GroupLimitResolution::Ready(resolved) => resolved,
            GroupLimitResolution::Unanswered(absence) => {
                return Ok(PlannedQuery::Unanswered {
                    metric_index: indexes.0,
                    view_index: indexes.1,
                    absence,
                });
            }
        };
    Ok(PlannedQuery::Single {
        metric_index: indexes.0,
        view_index: indexes.1,
        def: Box::new(metric.def.clone()),
        view: UnbatchedView::Timeseries {
            bucket: *bucket,
            dimensions: dimensions.clone(),
        },
        query: compile_timeseries_query(
            &metric.def,
            req,
            (*bucket).into(),
            dimensions,
            &metric.filters,
            resolved.as_ref(),
        ),
    })
}

enum GroupLimitResolution {
    Ready(Option<ResolvedGroupLimit>),
    Unanswered(ViewAbsence),
}

fn resolve_group_limit(
    limit: Option<&ValidatedGroupLimit>,
    dimensions: &[String],
    filters: &[ValidatedDimensionFilter],
    rankings: &RankingResults,
) -> Result<GroupLimitResolution, CanonicalError> {
    let Some(limit) = limit else {
        return Ok(GroupLimitResolution::Ready(None));
    };

    let key = ranking_policy_key(limit, dimensions, filters);
    if let Some(absence) = rankings.absences.get(&key) {
        return Ok(GroupLimitResolution::Unanswered(absence.clone()));
    }

    let groups =
        rankings.groups.get(&key).cloned().ok_or_else(|| {
            CanonicalError::internal("missing metric group ranking result").create()
        })?;
    Ok(GroupLimitResolution::Ready(Some(ResolvedGroupLimit {
        groups,
        include_remainder: limit.include_remainder,
    })))
}

fn ranking_policy_key(
    limit: &ValidatedGroupLimit,
    dimensions: &[String],
    filters: &[ValidatedDimensionFilter],
) -> RankingPolicyKey {
    RankingPolicyKey {
        rank_metric_key: limit.rank_by.key().to_owned(),
        dimensions: dimensions.to_vec(),
        filters: filters.to_vec(),
        count: limit.count,
    }
}

pub(crate) fn period_alias(item_index: usize) -> String {
    format!("m{item_index}")
}

pub(crate) fn period_compare_alias(item_index: usize) -> String {
    format!("m{item_index}_compare")
}

pub(crate) struct PeerAliases {
    pub target: String,
    pub p25: String,
    pub median: String,
    pub p75: String,
    pub min: String,
    pub max: String,
    pub n: String,
}

pub(crate) fn peer_aliases(item_index: usize) -> PeerAliases {
    PeerAliases {
        target: format!("m{item_index}_target"),
        p25: format!("m{item_index}_p25"),
        median: format!("m{item_index}_median"),
        p75: format!("m{item_index}_p75"),
        min: format!("m{item_index}_min"),
        max: format!("m{item_index}_max"),
        n: format!("m{item_index}_n"),
    }
}

#[derive(Debug, Deserialize)]
pub struct PeriodWideRow {
    pub entity_id: String,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct PeerWideRow {
    pub entity_id: String,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

pub fn demux_period_rows(
    items: &[BatchItem],
    rows: Vec<PeriodWideRow>,
    compared: bool,
) -> Result<Vec<Vec<PeriodQueryRow>>, CanonicalError> {
    let mut per_item: Vec<Vec<PeriodQueryRow>> = items.iter().map(|_| Vec::new()).collect();
    for row in rows {
        for (item_index, item_rows) in per_item.iter_mut().enumerate() {
            let value = wide_field(&row.extra, &period_alias(item_index))?;
            let compare_to = if compared {
                Some(wide_field(&row.extra, &period_compare_alias(item_index))?)
            } else {
                None
            };
            let narrow =
                json!({ "entity_id": row.entity_id, "value": value, "compare_to": compare_to });
            item_rows.push(decode_narrow_row(narrow)?);
        }
    }
    Ok(per_item)
}

pub fn demux_peer_rows(
    items: &[BatchItem],
    rows: Vec<PeerWideRow>,
) -> Result<Vec<Vec<PeerQueryRow>>, CanonicalError> {
    let mut per_item: Vec<Vec<PeerQueryRow>> = items.iter().map(|_| Vec::new()).collect();
    for row in rows {
        for (item_index, item_rows) in per_item.iter_mut().enumerate() {
            let aliases = peer_aliases(item_index);
            // Rebuilt as a narrow JSON row and decoded through PeerQueryRow so
            // its deserializers apply — ClickHouse quotes UInt64 in JSON output
            // (output_format_json_quote_64bit_integers), so `n` arrives as a
            // string and needs the optional_u64 path.
            let narrow = json!({
                "entity_id": row.entity_id,
                "target_value": wide_field(&row.extra, &aliases.target)?,
                "p25": wide_field(&row.extra, &aliases.p25)?,
                "median": wide_field(&row.extra, &aliases.median)?,
                "p75": wide_field(&row.extra, &aliases.p75)?,
                "min": wide_field(&row.extra, &aliases.min)?,
                "max": wide_field(&row.extra, &aliases.max)?,
                "n": wide_field(&row.extra, &aliases.n)?,
            });
            item_rows.push(decode_narrow_row(narrow)?);
        }
    }
    Ok(per_item)
}

fn wide_field<'a>(
    extra: &'a HashMap<String, serde_json::Value>,
    alias: &str,
) -> Result<&'a serde_json::Value, CanonicalError> {
    extra.get(alias).ok_or_else(|| {
        tracing::error!(alias = %alias, "batched metric result row missing item alias");
        CanonicalError::internal("metric result shape mismatch").create()
    })
}

fn decode_narrow_row<T: serde::de::DeserializeOwned>(
    narrow: serde_json::Value,
) -> Result<T, CanonicalError> {
    serde_json::from_value(narrow).map_err(|e| {
        tracing::error!(error = %e, "failed to decode demuxed metric result row");
        CanonicalError::internal("failed to parse query results").create()
    })
}

#[cfg(test)]
mod tests {
    use crate::domain::metric_results::validation::ValidatedEntitySelection;
    use std::collections::BTreeSet;

    use super::*;
    use chrono::NaiveDate;
    use serde_json::json;

    use crate::domain::metric_definitions::definition::{
        AliasCollapse, ComputationSpec, MetricBase, MetricDirection, MetricFormat, MetricInput,
        MetricInputRole, ObservationRelation, ObservationSource,
    };
    use crate::domain::metric_results::validation::ValidatedMetricRequest;

    fn def(key: &str, cohort_key: Option<&str>) -> MetricDefinition {
        MetricDefinition {
            transform: None,
            base: MetricBase {
                key: key.to_owned(),
                label: key.to_owned(),
                short_label: None,
                description: None,
                explanation: None,
                entity_type: "person".to_owned(),
                format: MetricFormat::Integer,
                unit: None,
                direction: MetricDirection::HigherIsBetter,
                peer_cohort_key: cohort_key.map(str::to_owned),
                allowed_dimensions: vec!["tool".to_owned()],
            },
            spec: ComputationSpec::Sum {
                value: MetricInput {
                    role: MetricInputRole::Value,
                    observation: ObservationSource::Managed(
                        ObservationRelation::parse("ai_metric_observations")
                            .unwrap_or_else(|| panic!("fixture relation must parse")),
                    ),
                    source_key: "ai_usage".to_owned(),
                    measure_key: format!("{key}_measure"),
                    alias_collapse: AliasCollapse::Sum,
                },
            },
        }
    }

    fn request(metrics: Vec<ValidatedMetricRequest>) -> ValidatedMetricResultsRequest {
        ValidatedMetricResultsRequest {
            ctx: crate::domain::metric_results::test_ctx(uuid::Uuid::from_u128(0x1967)),
            entity: ValidatedEntitySelection::Person {
                ids: vec![uuid::Uuid::from_u128(1)],
            },
            from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap_or_default(),
            to: NaiveDate::from_ymd_opt(2026, 1, 31).unwrap_or_default(),
            compare_to: None,
            metrics,
        }
    }

    fn views(views: Vec<ValidatedMetricView>, key: &str) -> ValidatedMetricRequest {
        ValidatedMetricRequest {
            def: def(key, Some("org_unit")),
            filters: vec![],
            views,
        }
    }

    #[test]
    fn plan_reads_the_unattributed_view_on_its_own() -> Result<(), CanonicalError> {
        let req = request(vec![views(vec![ValidatedMetricView::Unattributed], "m_a")]);

        let planned = plan_queries(
            &req,
            &RankingResults::default(),
            PeerPopulation::DeclaredCohort,
        )?;

        assert!(matches!(
            planned.as_slice(),
            [PlannedQuery::Single {
                view: UnbatchedView::Unattributed,
                ..
            }]
        ));
        Ok(())
    }

    #[test]
    fn plan_reads_source_presence_once_for_each_source() -> Result<(), CanonicalError> {
        let mut other_source = views(vec![ValidatedMetricView::SourcePresence], "m_c");
        let ComputationSpec::Sum { value } = &mut other_source.def.spec else {
            panic!("fixture must be sum");
        };
        value.source_key = "ai_cost".to_owned();
        let req = request(vec![
            views(vec![ValidatedMetricView::SourcePresence], "m_a"),
            views(vec![ValidatedMetricView::SourcePresence], "m_b"),
            other_source,
        ]);

        let planned = plan_queries(
            &req,
            &RankingResults::default(),
            PeerPopulation::DeclaredCohort,
        )?;

        let mut batches: Vec<Vec<usize>> = planned
            .iter()
            .map(|query| match query {
                PlannedQuery::SourcePresenceBatch { items, .. } => {
                    items.iter().map(|item| item.metric_index).collect()
                }
                other => panic!("expected a presence batch, got {other:?}"),
            })
            .collect();
        batches.sort();
        assert_eq!(batches, vec![vec![0, 1], vec![2]]);
        Ok(())
    }

    #[test]
    fn plan_groups_period_and_peer_views_into_batches() -> Result<(), CanonicalError> {
        let req = request(
            ["m_a", "m_b", "m_c"]
                .into_iter()
                .map(|key| {
                    views(
                        vec![
                            ValidatedMetricView::Period,
                            ValidatedMetricView::Peer {
                                cohort_key: "org_unit".to_owned(),
                            },
                            ValidatedMetricView::Timeseries {
                                bucket: Bucket::Day,
                                dimensions: vec![],
                                group_limit: None,
                            },
                        ],
                        key,
                    )
                })
                .collect(),
        );
        let planned = plan_queries(
            &req,
            &RankingResults::default(),
            PeerPopulation::DeclaredCohort,
        )?;
        assert_eq!(planned.len(), 5);
        let (mut period_batches, mut peer_batches, mut singles) = (0, 0, 0);
        for query in &planned {
            match query {
                PlannedQuery::PeriodBatch { items, .. } => {
                    period_batches += 1;
                    assert_eq!(
                        items
                            .iter()
                            .map(|i| (i.metric_index, i.view_index))
                            .collect::<Vec<_>>(),
                        vec![(0, 0), (1, 0), (2, 0)]
                    );
                }
                PlannedQuery::PeerBatch { items, .. } => {
                    peer_batches += 1;
                    assert_eq!(
                        items
                            .iter()
                            .map(|i| (i.metric_index, i.view_index))
                            .collect::<Vec<_>>(),
                        vec![(0, 1), (1, 1), (2, 1)]
                    );
                }
                PlannedQuery::Single {
                    metric_index,
                    view_index,
                    view: UnbatchedView::Timeseries { .. },
                    ..
                } => {
                    singles += 1;
                    assert_eq!(*view_index, 2);
                    assert!(*metric_index < 3);
                }
                PlannedQuery::Single { .. } => panic!("unexpected single view kind"),
                PlannedQuery::SourcePresenceBatch { .. } => panic!("no presence view was asked"),
                PlannedQuery::Unanswered { .. } => {
                    panic!("no view should settle before planning here")
                }
            }
        }
        assert_eq!((period_batches, peer_batches, singles), (1, 1, 3));
        Ok(())
    }

    #[test]
    fn plan_splits_peer_batches_by_cohort_key() -> Result<(), CanonicalError> {
        let req = request(vec![
            views(
                vec![ValidatedMetricView::Peer {
                    cohort_key: "org_unit".to_owned(),
                }],
                "m_a",
            ),
            views(
                vec![ValidatedMetricView::Peer {
                    cohort_key: "team".to_owned(),
                }],
                "m_b",
            ),
        ]);
        let planned = plan_queries(
            &req,
            &RankingResults::default(),
            PeerPopulation::DeclaredCohort,
        )?;
        assert_eq!(planned.len(), 2);
        assert!(
            planned
                .iter()
                .all(|q| matches!(q, PlannedQuery::PeerBatch { items, .. } if items.len() == 1))
        );
        Ok(())
    }

    #[test]
    fn ranking_plans_are_shared_only_for_identical_policies() {
        let rank_by = def("m_rank", Some("org_unit"));
        let limited = |count| ValidatedMetricView::Timeseries {
            bucket: Bucket::Week,
            dimensions: vec!["tool".to_owned()],
            group_limit: Some(ValidatedGroupLimit {
                count,
                rank_by: Box::new(rank_by.clone()),
                include_remainder: true,
            }),
        };
        let req = request(vec![
            views(vec![limited(10)], "m_a"),
            views(vec![limited(10)], "m_b"),
            views(vec![limited(5)], "m_c"),
        ]);
        let rankings = plan_rankings(&req);
        assert_eq!(rankings.len(), 2);
        assert_eq!(
            rankings
                .iter()
                .map(|ranking| ranking.key.count)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([5, 10])
        );
        assert!(rankings.iter().all(|ranking| {
            ranking.key.rank_metric_key == "m_rank"
                && ranking
                    .query
                    .params
                    .iter()
                    .any(|value| value == "00000000-0000-0000-0000-000000000001")
        }));
    }

    #[test]
    fn rollup_and_timeseries_share_identical_ranking_policy() {
        let rank_by = def("m_rank", Some("org_unit"));
        let limit = || ValidatedGroupLimit {
            count: 10,
            rank_by: Box::new(rank_by.clone()),
            include_remainder: true,
        };
        let req = request(vec![views(
            vec![
                ValidatedMetricView::Timeseries {
                    bucket: Bucket::Week,
                    dimensions: vec!["tool".to_owned()],
                    group_limit: Some(limit()),
                },
                ValidatedMetricView::Rollup {
                    dimensions: vec!["tool".to_owned()],
                    group_limit: Some(limit()),
                },
            ],
            "m_a",
        )]);

        assert_eq!(plan_rankings(&req).len(), 1);
    }

    #[test]
    fn a_failed_ranking_fails_only_the_views_that_asked_for_it() -> Result<(), CanonicalError> {
        let rank_by = def("m_rank", Some("org_unit"));
        let limit = ValidatedGroupLimit {
            count: 10,
            rank_by: Box::new(rank_by),
            include_remainder: true,
        };
        let req = request(vec![views(
            vec![
                ValidatedMetricView::Period,
                ValidatedMetricView::Timeseries {
                    bucket: Bucket::Week,
                    dimensions: vec!["tool".to_owned()],
                    group_limit: Some(limit.clone()),
                },
                ValidatedMetricView::Rollup {
                    dimensions: vec!["tool".to_owned()],
                    group_limit: Some(limit),
                },
            ],
            "m_a",
        )]);
        let planned_ranking = plan_rankings(&req);
        let mut rankings = RankingResults::default();
        rankings.absences.insert(
            planned_ranking[0].key.clone(),
            ViewAbsence::from_query_error("Code: 241. Memory limit exceeded"),
        );

        let planned = plan_queries(&req, &rankings, PeerPopulation::DeclaredCohort)?;

        assert_eq!(planned.len(), 3);
        assert!(
            planned
                .iter()
                .any(|query| matches!(query, PlannedQuery::PeriodBatch { .. })),
            "the period view must still plan a real query"
        );
        for view_index in [1, 2] {
            assert!(
                planned.iter().any(|query| matches!(
                    query,
                    PlannedQuery::Unanswered {
                        metric_index: 0,
                        view_index: index,
                        ..
                    } if *index == view_index
                )),
                "the group-limited view {view_index} must settle in its own slot"
            );
        }
        Ok(())
    }

    fn items(count: usize) -> Vec<BatchItem> {
        (0..count)
            .map(|i| BatchItem {
                metric_index: i,
                view_index: 0,
                def: def(&format!("m_{i}"), None),
            })
            .collect()
    }

    #[test]
    fn demux_period_maps_aliases_and_preserves_null() {
        let rows = vec![PeriodWideRow {
            entity_id: "00000000-0000-0000-0000-00000000000a".to_owned(),
            extra: [
                ("m0".to_owned(), json!(1.5)),
                ("m1".to_owned(), json!(null)),
            ]
            .into_iter()
            .collect(),
        }];
        let Ok(per_item) = demux_period_rows(&items(2), rows, false) else {
            panic!("expected demux to succeed");
        };
        assert_eq!(per_item[0][0].value, Some(1.5));
        assert_eq!(per_item[1][0].value, None);
        assert!(
            per_item
                .iter()
                .all(|rows| rows[0].entity_id == "00000000-0000-0000-0000-00000000000a")
        );
    }

    #[test]
    fn demux_period_reads_the_comparison_column() {
        let rows = vec![PeriodWideRow {
            entity_id: "00000000-0000-0000-0000-00000000000a".to_owned(),
            extra: [
                ("m0".to_owned(), json!(4.0)),
                ("m0_compare".to_owned(), json!(2.0)),
            ]
            .into_iter()
            .collect(),
        }];

        let Ok(per_item) = demux_period_rows(&items(1), rows, true) else {
            panic!("expected demux to succeed");
        };

        assert_eq!(per_item[0][0].value, Some(4.0));
        assert_eq!(per_item[0][0].compare_to, Some(2.0));
    }

    #[test]
    fn demux_period_fails_when_the_comparison_column_is_absent() {
        let rows = vec![PeriodWideRow {
            entity_id: "00000000-0000-0000-0000-00000000000a".to_owned(),
            extra: [("m0".to_owned(), json!(4.0))].into_iter().collect(),
        }];

        assert!(demux_period_rows(&items(1), rows, true).is_err());
    }

    #[test]
    fn demux_peer_parses_quoted_n() {
        let rows = vec![PeerWideRow {
            entity_id: "00000000-0000-0000-0000-00000000000a".to_owned(),
            extra: [
                ("m0_target".to_owned(), json!(3.0)),
                ("m0_p25".to_owned(), json!(null)),
                ("m0_median".to_owned(), json!(null)),
                ("m0_p75".to_owned(), json!(null)),
                ("m0_min".to_owned(), json!(null)),
                ("m0_max".to_owned(), json!(null)),
                ("m0_n".to_owned(), json!("7")),
            ]
            .into_iter()
            .collect(),
        }];
        let Ok(per_item) = demux_peer_rows(&items(1), rows) else {
            panic!("expected demux to succeed");
        };
        let row = &per_item[0][0];
        assert_eq!(row.target_value, Some(3.0));
        assert_eq!(row.n, Some(7));
        assert_eq!(row.median, None);
    }

    #[test]
    fn demux_missing_alias_is_internal_error() {
        let period_rows = vec![PeriodWideRow {
            entity_id: "00000000-0000-0000-0000-00000000000a".to_owned(),
            extra: HashMap::new(),
        }];
        assert!(demux_period_rows(&items(1), period_rows, false).is_err());

        let peer_rows = vec![PeerWideRow {
            entity_id: "00000000-0000-0000-0000-00000000000a".to_owned(),
            extra: [("m0_target".to_owned(), json!(1.0))].into_iter().collect(),
        }];
        assert!(demux_peer_rows(&items(1), peer_rows).is_err());
    }
}
