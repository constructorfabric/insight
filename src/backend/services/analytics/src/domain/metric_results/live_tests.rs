use chrono::NaiveDate;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use insight_external_sources::ExternalSourceRegistry;

use super::batch::{
    BatchItem, PeriodWideRow, RankedDimension, RankedGroup, ResolvedGroupLimit, demux_period_rows,
};
use super::builder::{
    build_breakdown_view, build_period_view, build_source_presence_view, build_timeseries_view,
};
use super::compiler::{
    BreakdownQueryRow, CompiledQuery, SourcePresenceQueryRow, TimeseriesQueryRow,
    compile_breakdown_query, compile_period_batch_query, compile_source_presence_query,
    compile_timeseries_query,
};
use super::dto::MetricResultViewDto;
use super::failure::ViewAbsence;
use super::validation::{DateWindow, ValidatedEntitySelection, ValidatedMetricResultsRequest};
use super::view::Bucket;
use crate::domain::metric_definitions::definition::ValueTransform;
use crate::domain::metric_definitions::definition::{
    AliasCollapse, ComputationSpec, CustomObservationSql, MetricBase, MetricDefinition,
    MetricDirection, MetricFormat, MetricInput, MetricInputRole, MissingNumerator,
    ObservationSource, RatioDenominatorAggregation,
};
use crate::domain::not_ready::NotReadyReason;
use crate::live_clickhouse::client_or_skip;

const TENANT: Uuid = Uuid::from_u128(0x2581);
const OTHER_TENANT: Uuid = Uuid::from_u128(0x2582);
const PERSON: Uuid = Uuid::from_u128(0xfeed);

fn nullable_date_sql() -> String {
    format!(
        "SELECT \
            '{TENANT}' AS insight_tenant_id, \
            'custom_repro' AS source_key, \
            'person' AS entity_type, \
            '{PERSON}' AS entity_id, \
            CAST(toDate('2026-08-13') + number AS Nullable(Date)) AS metric_date, \
            'repro_value' AS measure_key, \
            now() AS observed_at, \
            toFloat64(number + 1) AS value, \
            CAST(NULL AS Nullable(String)) AS subject_key, \
            CAST([] AS Array(Tuple(key String, value String, label Nullable(String)))) AS dimensions \
        FROM numbers(4)"
    )
}

fn disjoint_groups_sql() -> String {
    let row = |repo: &str, day: &str, value: &str, measure: &str| {
        format!(
            "SELECT                 '{TENANT}' AS insight_tenant_id,                 'custom_repro' AS source_key,                 'person' AS entity_type,                 '{PERSON}' AS entity_id,                 CAST(toDate('{day}') AS Nullable(Date)) AS metric_date,                 '{measure}' AS measure_key,                 now() AS observed_at,                 toFloat64({value}) AS value,                 CAST(NULL AS Nullable(String)) AS subject_key,                 CAST([('repository', '{repo}', NULL)] AS Array(Tuple(key String, value String, label Nullable(String)))) AS dimensions"
        )
    };
    [
        row("org/a", "2026-08-15", "10", "repro_value"),
        row("org/a", "2026-08-16", "0", "repro_denominator"),
        row("org/b", "2026-08-13", "20", "repro_value"),
        row("org/b", "2026-08-13", "4", "repro_denominator"),
    ]
    .join(" UNION ALL ")
}

fn nullable_date_metric() -> MetricDefinition {
    MetricDefinition {
        transform: None,
        base: MetricBase {
            key: "custom.nullable_date_repro".to_owned(),
            label: "Nullable date repro".to_owned(),
            short_label: None,
            description: None,
            explanation: None,
            entity_type: "person".to_owned(),
            format: MetricFormat::Integer,
            unit: None,
            direction: MetricDirection::HigherIsBetter,
            peer_cohort_key: None,
            allowed_dimensions: Vec::new(),
        },
        spec: ComputationSpec::Sum {
            value: MetricInput {
                role: MetricInputRole::Value,
                observation: ObservationSource::Custom(
                    CustomObservationSql::new(nullable_date_sql()).unwrap_or_else(|reason| {
                        panic!("fixture SQL must pass the gate: {reason}")
                    }),
                ),
                source_key: "custom_repro".to_owned(),
                measure_key: "repro_value".to_owned(),
                alias_collapse: AliasCollapse::Sum,
            },
        },
    }
}

fn request() -> ValidatedMetricResultsRequest {
    ValidatedMetricResultsRequest {
        ctx: crate::domain::metric_results::test_ctx(TENANT),
        entity: ValidatedEntitySelection::Person { ids: vec![PERSON] },
        from: NaiveDate::from_ymd_opt(2026, 8, 13).unwrap_or_default(),
        to: NaiveDate::from_ymd_opt(2026, 8, 16).unwrap_or_default(),
        compare_to: None,
        metrics: Vec::new(),
    }
}

async fn fetch_rows<T: DeserializeOwned>(
    ch: &insight_clickhouse::Client,
    req: &ValidatedMetricResultsRequest,
    query: &CompiledQuery,
) -> anyhow::Result<Vec<T>> {
    let mut ch_query = ch.scoped(&req.ctx)?.query(&query.sql)?;
    for param in &query.params {
        ch_query = ch_query.bind(param.as_str());
    }

    let raw_bytes = ch_query.fetch_bytes("JSONEachRow")?.collect().await?;
    raw_bytes
        .split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).map_err(Into::into))
        .collect()
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_row_of_another_measure_makes_the_source_present() -> anyhow::Result<()> {
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };
    let mut def = nullable_date_metric();
    let ComputationSpec::Sum { value } = &mut def.spec else {
        panic!("fixture must be sum");
    };
    value.measure_key = "a_measure_with_no_rows".to_owned();
    let without_rows = Uuid::from_u128(0xbeef);
    let mut req = request();
    req.entity = ValidatedEntitySelection::Person {
        ids: vec![PERSON, without_rows],
    };

    let query = compile_source_presence_query(&def, &req);
    let rows: Vec<SourcePresenceQueryRow> = fetch_rows(&ch, &req, &query).await?;

    let MetricResultViewDto::SourcePresence { values } = build_source_presence_view(&req, &rows)
    else {
        panic!("expected a source presence view");
    };
    let answered: Vec<(String, bool)> = values
        .into_iter()
        .map(|value| (value.entity_id, value.present))
        .collect();
    assert_eq!(
        answered,
        vec![
            (PERSON.to_string(), true),
            (without_rows.to_string(), false)
        ]
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_windowed_period_batch_answers_each_window_from_one_scan() -> anyhow::Result<()> {
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };
    let mut req = request();
    req.from = NaiveDate::from_ymd_opt(2026, 8, 15).unwrap_or_default();
    req.to = NaiveDate::from_ymd_opt(2026, 8, 16).unwrap_or_default();
    req.compare_to = Some(DateWindow {
        from: NaiveDate::from_ymd_opt(2026, 8, 13).unwrap_or_default(),
        to: NaiveDate::from_ymd_opt(2026, 8, 14).unwrap_or_default(),
    });

    for multiplier in [None, Some(10.0)] {
        let mut def = nullable_date_metric();
        def.transform = multiplier.map(|multiplier| ValueTransform {
            multiplier: Some(multiplier),
            offset: None,
            clamp_min: None,
            clamp_max: None,
        });
        let scale = multiplier.unwrap_or(1.0);

        let query = compile_period_batch_query(&[&def], &req, &[]);
        let rows: Vec<PeriodWideRow> = fetch_rows(&ch, &req, &query)
            .await
            .map_err(|e| anyhow::anyhow!("multiplier {multiplier:?}: {e}"))?;
        let items = vec![BatchItem {
            metric_index: 0,
            view_index: 0,
            def: def.clone(),
        }];
        let per_item = demux_period_rows(&items, rows, req.compare_to.is_some())?;

        let MetricResultViewDto::Period { values } =
            build_period_view(&def, &req, per_item.into_iter().next().unwrap_or_default())
        else {
            anyhow::bail!("multiplier {multiplier:?}: expected a period view");
        };
        let [ref one] = values[..] else {
            anyhow::bail!(
                "multiplier {multiplier:?}: expected one entity, got {}",
                values.len()
            );
        };
        anyhow::ensure!(
            one.value == Some(7.0 * scale),
            "multiplier {multiplier:?}: the primary window must sum 3 + 4, got {:?}",
            one.value
        );
        anyhow::ensure!(
            one.compare_to == Some(3.0 * scale),
            "multiplier {multiplier:?}: the comparison window must sum 1 + 2, got {:?}",
            one.compare_to
        );
    }
    Ok(())
}

fn disjoint_ratio_metric() -> MetricDefinition {
    let sql = disjoint_groups_sql();
    MetricDefinition {
        transform: None,
        base: MetricBase {
            key: "custom.disjoint_ratio".to_owned(),
            label: "Disjoint ratio".to_owned(),
            short_label: None,
            description: None,
            explanation: None,
            entity_type: "person".to_owned(),
            format: MetricFormat::Percent,
            unit: None,
            direction: MetricDirection::HigherIsBetter,
            peer_cohort_key: None,
            allowed_dimensions: vec!["repository".to_owned()],
        },
        spec: ComputationSpec::Ratio {
            numerator: MetricInput {
                role: MetricInputRole::Numerator,
                observation: ObservationSource::Custom(
                    CustomObservationSql::new(sql.clone()).unwrap_or_else(|reason| {
                        panic!("fixture SQL must pass the gate: {reason}")
                    }),
                ),
                source_key: "custom_repro".to_owned(),
                measure_key: "repro_value".to_owned(),
                alias_collapse: AliasCollapse::Sum,
            },
            denominator: MetricInput {
                role: MetricInputRole::Denominator,
                observation: ObservationSource::Custom(
                    CustomObservationSql::new(sql).unwrap_or_else(|reason| {
                        panic!("fixture SQL must pass the gate: {reason}")
                    }),
                ),
                source_key: "custom_repro".to_owned(),
                measure_key: "repro_denominator".to_owned(),
                alias_collapse: AliasCollapse::Sum,
            },
            scale: 100.0,
            denominator_aggregation: RatioDenominatorAggregation::Sum,
            missing_numerator: MissingNumerator::Null,
        },
    }
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_windowed_breakdown_reports_presence_apart_from_value() -> anyhow::Result<()> {
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };
    let def = disjoint_ratio_metric();
    let mut req = request();
    req.from = NaiveDate::from_ymd_opt(2026, 8, 15).unwrap_or_default();
    req.to = NaiveDate::from_ymd_opt(2026, 8, 16).unwrap_or_default();
    req.compare_to = Some(DateWindow {
        from: NaiveDate::from_ymd_opt(2026, 8, 13).unwrap_or_default(),
        to: NaiveDate::from_ymd_opt(2026, 8, 14).unwrap_or_default(),
    });
    let dimensions = vec!["repository".to_owned()];

    let query = compile_breakdown_query(&def, &req, &dimensions, &[]);
    let rows: Vec<BreakdownQueryRow> = fetch_rows(&ch, &req, &query).await?;
    let view = build_breakdown_view(&req, &dimensions, rows, &ExternalSourceRegistry::default())?;
    let MetricResultViewDto::Breakdown { values, .. } = view else {
        anyhow::bail!("expected a breakdown view");
    };

    let group = |repo: &str| {
        values.iter().find(|value| {
            value
                .dimensions
                .iter()
                .any(|dimension| dimension.value == repo)
        })
    };
    let Some(a) = group("org/a") else {
        anyhow::bail!("org/a must be in the combined row set");
    };
    let Some(b) = group("org/b") else {
        anyhow::bail!("org/b must be in the combined row set");
    };

    anyhow::ensure!(
        a.present == Some(true) && a.value.is_none(),
        "org/a must be present in the primary window with a NULL value, got {:?}",
        (a.present, a.value)
    );
    let Some(ref a_window) = a.compare_to else {
        anyhow::bail!("expected a comparison window for org/a");
    };
    anyhow::ensure!(
        !a_window.present,
        "org/a has no rows in the comparison window, got present={}",
        a_window.present
    );

    let Some(ref b_window) = b.compare_to else {
        anyhow::bail!("expected a comparison window for org/b");
    };
    anyhow::ensure!(
        b.present == Some(false),
        "org/b has no rows in the primary window, got {:?}",
        b.present
    );
    anyhow::ensure!(
        b_window.present && b_window.value == Some(500.0),
        "org/b must read 100 * 20 / 4 in the comparison window, got {:?}",
        (b_window.present, b_window.value)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_windowed_breakdown_transforms_every_window_column() -> anyhow::Result<()> {
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };
    let mut def = nullable_date_metric();
    def.base.allowed_dimensions = vec!["tool".to_owned()];
    def.transform = Some(ValueTransform {
        multiplier: Some(10.0),
        offset: None,
        clamp_min: None,
        clamp_max: None,
    });
    let mut req = request();
    req.from = NaiveDate::from_ymd_opt(2026, 8, 15).unwrap_or_default();
    req.to = NaiveDate::from_ymd_opt(2026, 8, 16).unwrap_or_default();
    req.compare_to = Some(DateWindow {
        from: NaiveDate::from_ymd_opt(2026, 8, 13).unwrap_or_default(),
        to: NaiveDate::from_ymd_opt(2026, 8, 14).unwrap_or_default(),
    });
    let dimensions = vec!["tool".to_owned()];

    let query = compile_breakdown_query(&def, &req, &dimensions, &[]);
    let rows: Vec<BreakdownQueryRow> = fetch_rows(&ch, &req, &query).await?;

    let view = build_breakdown_view(&req, &dimensions, rows, &ExternalSourceRegistry::default())?;
    let MetricResultViewDto::Breakdown { values, .. } = view else {
        anyhow::bail!("expected a breakdown view");
    };
    let [ref one] = values[..] else {
        anyhow::bail!("expected one dimension group, got {}", values.len());
    };
    anyhow::ensure!(
        one.value == Some(70.0),
        "the primary window must be the transformed 3 + 4, got {:?}",
        one.value
    );
    let Some(ref window) = one.compare_to else {
        anyhow::bail!("expected a comparison window");
    };
    anyhow::ensure!(
        window.value == Some(30.0) && window.present,
        "the comparison window must be present and transformed, got {:?}",
        (window.value, window.present)
    );
    anyhow::ensure!(
        one.present == Some(true),
        "the group is observed in the primary window too, got {:?}",
        one.present
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn timeseries_over_nullable_metric_date_builds_every_bucket() -> anyhow::Result<()> {
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };
    let def = nullable_date_metric();
    let req = request();

    for bucket in [Bucket::Day, Bucket::Week, Bucket::Month] {
        let query = compile_timeseries_query(&def, &req, bucket.into(), &[], &[], None);
        let rows: Vec<TimeseriesQueryRow> = fetch_rows(&ch, &req, &query)
            .await
            .map_err(|e| anyhow::anyhow!("bucket {bucket:?}: {e}"))?;

        let view = build_timeseries_view(&def, &req, bucket, &[], rows)?;
        let MetricResultViewDto::Timeseries { series, .. } = view else {
            anyhow::bail!("bucket {bucket:?}: expected a timeseries view");
        };
        let [ref one] = series[..] else {
            anyhow::bail!(
                "bucket {bucket:?}: expected one series, got {}",
                series.len()
            );
        };
        anyhow::ensure!(
            one.total == Some(10.0),
            "bucket {bucket:?}: total must sum all four observations, got {:?}",
            one.total
        );
        let observed: f64 = one.points.iter().filter_map(|point| point.value).sum();
        anyhow::ensure!(
            (observed - 10.0).abs() < f64::EPSILON,
            "bucket {bucket:?}: bucketed points must carry the observations, got {observed}"
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn capped_timeseries_over_nullable_metric_date_builds() -> anyhow::Result<()> {
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };
    let mut def = nullable_date_metric();
    def.base.allowed_dimensions = vec!["tool".to_owned()];
    let req = request();
    let dimensions = vec!["tool".to_owned()];
    let group_limit = ResolvedGroupLimit {
        groups: vec![RankedGroup {
            rank: 1,
            dimensions: vec![RankedDimension {
                value: "__unknown__".to_owned(),
                label: None,
            }],
        }],
        include_remainder: true,
    };

    let query = compile_timeseries_query(
        &def,
        &req,
        Bucket::Day.into(),
        &dimensions,
        &[],
        Some(&group_limit),
    );
    let rows: Vec<TimeseriesQueryRow> = fetch_rows(&ch, &req, &query).await?;

    let view = build_timeseries_view(&def, &req, Bucket::Day, &dimensions, rows)?;
    let MetricResultViewDto::Timeseries { series, .. } = view else {
        anyhow::bail!("expected a timeseries view");
    };
    let total: f64 = series.iter().filter_map(|s| s.total).sum();
    anyhow::ensure!(
        (total - 10.0).abs() < f64::EPSILON,
        "capped series totals must sum all four observations, got {total}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_real_missing_relation_error_reads_as_not_ready() -> anyhow::Result<()> {
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };

    let error = match ch
        .system_query("SELECT * FROM relation_absent_for_this_test")
        .fetch_bytes("JSONEachRow")
    {
        Err(e) => e.to_string(),
        Ok(mut cursor) => match cursor.collect().await {
            Err(e) => e.to_string(),
            Ok(_) => anyhow::bail!("the query over a missing relation must fail"),
        },
    };

    let absence = ViewAbsence::from_query_error(&error);
    anyhow::ensure!(
        matches!(
            absence,
            ViewAbsence::NotReady(NotReadyReason::SourceRelationMissing)
        ),
        "the live UNKNOWN_TABLE wording must read as not-ready, got {absence:?}"
    );
    Ok(())
}

/// Two tenants' rows for the same person, source and day: `observations`
/// holds the caller's value 1 and the other tenant's 100, `weights` the
/// caller's 1 and the other tenant's 100, and `view` reads `observations`.
struct TwoTenantTables {
    ch: insight_clickhouse::Client,
    observations: String,
    weights: String,
    view: String,
}

impl TwoTenantTables {
    async fn create(ch: &insight_clickhouse::Client) -> anyhow::Result<Self> {
        let suffix = Uuid::now_v7().simple();
        let tables = Self {
            ch: ch.clone(),
            observations: format!("two_tenant_observations_{suffix}"),
            weights: format!("two_tenant_weights_{suffix}"),
            view: format!("two_tenant_view_{suffix}"),
        };
        let (observations, weights, view) = (&tables.observations, &tables.weights, &tables.view);
        for statement in [
            format!(
                "CREATE TABLE {observations} (insight_tenant_id UUID, entity_id String, \
                 metric_date Date, value Float64) ENGINE = MergeTree ORDER BY insight_tenant_id"
            ),
            format!(
                "INSERT INTO {observations} VALUES \
                 ('{TENANT}', '{PERSON}', '2026-08-14', 1), \
                 ('{OTHER_TENANT}', '{PERSON}', '2026-08-14', 100)"
            ),
            format!(
                "CREATE TABLE {weights} (insight_tenant_id UUID, entity_id String, weight Float64) \
                 ENGINE = MergeTree ORDER BY insight_tenant_id"
            ),
            format!(
                "INSERT INTO {weights} VALUES ('{TENANT}', '{PERSON}', 1), \
                 ('{OTHER_TENANT}', '{PERSON}', 100)"
            ),
            format!("CREATE VIEW {view} AS SELECT * FROM {observations}"),
        ] {
            ch.system_query(&statement).execute().await?;
        }
        Ok(tables)
    }

    async fn drop_all(&self) {
        for table in [&self.view, &self.observations, &self.weights] {
            let _ = self
                .ch
                .system_query(&format!("DROP TABLE IF EXISTS {table}"))
                .execute()
                .await;
        }
    }
}

/// A custom source emitting `value` per row of `from`, every row relabelled as
/// the caller's tenant — so the tenant predicate outside the source cannot tell
/// the other tenant's rows apart.
fn relabelled_source(value: &str, from: &str) -> String {
    format!(
        "SELECT toUUID('{TENANT}') AS insight_tenant_id, 'custom_repro' AS source_key, \
         'person' AS entity_type, entity_id, metric_date, 'repro_value' AS measure_key, \
         now() AS observed_at, toFloat64({value}) AS value, \
         CAST(NULL AS Nullable(String)) AS subject_key, \
         CAST([] AS Array(Tuple(key String, value String, label Nullable(String)))) AS dimensions \
         FROM {from}"
    )
}

/// The caller's period total for a custom source built over the two tenants'
/// tables. Every source below reads only the caller's value 1 when bound to the
/// tenant, and folds in the other tenant's 100 when it is not.
async fn callers_period_total(
    source: impl FnOnce(&TwoTenantTables) -> String,
) -> anyhow::Result<Option<f64>> {
    let Some(ch) = client_or_skip() else {
        return Ok(None);
    };
    let tables = TwoTenantTables::create(&ch).await?;
    let total = async {
        let mut def = nullable_date_metric();
        let ComputationSpec::Sum { value } = &mut def.spec else {
            anyhow::bail!("fixture must be a sum");
        };
        value.observation = ObservationSource::Custom(
            CustomObservationSql::new(source(&tables))
                .map_err(|reason| anyhow::anyhow!("fixture SQL must pass the gate: {reason}"))?,
        );
        let req = request();
        let query = compile_period_batch_query(&[&def], &req, &[]);
        let rows = fetch_rows::<PeriodWideRow>(&ch, &req, &query).await?;
        let items = vec![BatchItem {
            metric_index: 0,
            view_index: 0,
            def: def.clone(),
        }];
        let per_item = demux_period_rows(&items, rows, false)?;
        let MetricResultViewDto::Period { values } =
            build_period_view(&def, &req, per_item.into_iter().next().unwrap_or_default())
        else {
            anyhow::bail!("expected a period view");
        };
        Ok(values.iter().filter_map(|one| one.value).sum::<f64>())
    }
    .await;
    tables.drop_all().await;
    total.map(Some)
}

async fn assert_reads_only_the_callers_tenant(
    source: impl FnOnce(&TwoTenantTables) -> String,
) -> anyhow::Result<()> {
    let Some(total) = callers_period_total(source).await? else {
        return Ok(());
    };
    anyhow::ensure!(
        (total - 1.0).abs() < f64::EPSILON,
        "a custom source must read only the caller's tenant rows (1), got {total}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_custom_source_cannot_read_another_tenants_rows() -> anyhow::Result<()> {
    assert_reads_only_the_callers_tenant(|t| relabelled_source("value", &t.observations)).await
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_custom_source_in_a_nested_subquery_reads_only_the_callers_tenant() -> anyhow::Result<()>
{
    assert_reads_only_the_callers_tenant(|t| {
        relabelled_source(
            "value",
            &format!("(SELECT * FROM (SELECT * FROM {}))", t.observations),
        )
    })
    .await
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_custom_source_in_a_cte_reads_only_the_callers_tenant() -> anyhow::Result<()> {
    assert_reads_only_the_callers_tenant(|t| {
        format!(
            "WITH rows AS (SELECT * FROM {}) {}",
            t.observations,
            relabelled_source("value", "rows")
        )
    })
    .await
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_custom_source_in_a_join_reads_only_the_callers_tenant() -> anyhow::Result<()> {
    // Unbound, the join pairs every tenant's value with every tenant's weight.
    assert_reads_only_the_callers_tenant(|t| {
        relabelled_source(
            "value * weight",
            &format!("{} JOIN {} USING (entity_id)", t.observations, t.weights),
        )
    })
    .await
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_custom_source_in_a_union_reads_only_the_callers_tenant() -> anyhow::Result<()> {
    assert_reads_only_the_callers_tenant(|t| {
        format!(
            "{} UNION ALL {}",
            relabelled_source("value", &format!("{} WHERE value < 50", t.observations)),
            relabelled_source("value", &format!("{} WHERE value >= 50", t.observations)),
        )
    })
    .await
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_custom_source_in_a_scalar_subquery_reads_only_the_callers_tenant() -> anyhow::Result<()>
{
    // Unbound, the scalar is the other tenant's 100.
    assert_reads_only_the_callers_tenant(|t| {
        relabelled_source(
            &format!("(SELECT max(weight) FROM {})", t.weights),
            &t.observations,
        )
    })
    .await
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_custom_source_in_an_in_subquery_reads_only_the_callers_tenant() -> anyhow::Result<()> {
    // Unbound, both tenants' values match both tenants' weights.
    assert_reads_only_the_callers_tenant(|t| {
        relabelled_source(
            "value",
            &format!(
                "{} WHERE value IN (SELECT weight FROM {})",
                t.observations, t.weights
            ),
        )
    })
    .await
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_custom_source_over_a_view_reads_only_the_callers_tenant() -> anyhow::Result<()> {
    assert_reads_only_the_callers_tenant(|t| relabelled_source("value", &t.view)).await
}
