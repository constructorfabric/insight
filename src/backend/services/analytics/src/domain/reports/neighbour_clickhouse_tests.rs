use std::sync::Arc;

use uuid::Uuid;

use super::dto::{ReportExportFormat, ReportSubject};
use super::executor::{ReportExecutionContext, execute_report};
use super::executor_test_fixtures::{people_recipe, profile};
use super::export::{ReportWriterLimits, start_report_writer};
use super::planner::{ReportPlannerLimits, plan_report};
use super::query::ClickHouseReportQueryRunner;
use super::telemetry::ReportTelemetry;
use crate::domain::metric_definitions::definition::{
    AliasCollapse, ComputationSpec, CustomObservationSql, MetricInput, MetricInputRole,
    ObservationSource,
};
use crate::domain::metric_results::test_ctx;
use crate::live_clickhouse::{Observation, client_or_skip, create_observation_table};

const PERSON: u128 = 0x4422;
const TENANT_A_VALUE: f64 = 7.0;
const TENANT_B_VALUE: f64 = 900.0;
const METRIC_COLUMN: &str = "Metric 0";
const JANUARY: &str = "2026-01";

fn observation(tenant: Uuid, value: f64) -> Observation<'static> {
    Observation {
        tenant,
        source_key: "neighbour",
        measure_key: "value",
        person: Uuid::from_u128(PERSON),
        metric_date: "2026-01-05",
        value,
    }
}

fn january_value(csv: &str) -> anyhow::Result<Option<f64>> {
    let mut reader = ::csv::Reader::from_reader(csv.trim_start_matches('\u{feff}').as_bytes());
    let headers = reader.headers()?.clone();
    let column = |label: &str| {
        headers
            .iter()
            .position(|header| header == label)
            .ok_or_else(|| anyhow::anyhow!("no {label} column in {headers:?}"))
    };
    let (period, metric) = (column("Period")?, column(METRIC_COLUMN)?);
    for record in reader.records() {
        let record = record?;
        if record.get(period) != Some(JANUARY) {
            continue;
        }
        let cell = record.get(metric).unwrap_or_default();
        return Ok(if cell.is_empty() {
            None
        } else {
            Some(cell.parse()?)
        });
    }
    anyhow::bail!("no {JANUARY} row in {csv}")
}

async fn export_csv(
    ch: &insight_clickhouse::Client,
    tenant: Uuid,
    table: &str,
) -> anyhow::Result<String> {
    let profiles = [profile(PERSON, "Example Person")];
    let mut recipe = people_recipe(&profiles, 1);
    for metric in &mut recipe.metrics {
        metric.spec = ComputationSpec::Sum {
            value: MetricInput {
                role: MetricInputRole::Value,
                observation: ObservationSource::Custom(
                    CustomObservationSql::new(format!("SELECT * FROM {table}"))
                        .map_err(|reason| anyhow::anyhow!("fixture SQL: {reason}"))?,
                ),
                source_key: "neighbour".to_owned(),
                measure_key: "value".to_owned(),
                alias_collapse: AliasCollapse::Sum,
            },
        };
    }
    let plan = plan_report(
        &recipe,
        &profiles,
        ReportPlannerLimits {
            max_batch_cells: 100,
            max_total_cells: 100,
        },
    )?;

    let temp_dir = tempfile::tempdir()?;
    let subject = ReportSubject::People {
        ids: vec![Uuid::from_u128(PERSON)],
    };
    let permit = Arc::new(tokio::sync::Semaphore::new(1))
        .acquire_owned()
        .await?;
    let (sink, writer) = start_report_writer(
        ReportExportFormat::Csv,
        &plan,
        temp_dir.path().to_path_buf(),
        ReportWriterLimits {
            max_generated_bytes: 64 * 1024,
            max_xlsx_spool_bytes: 64 * 1024,
            channel_batches: 1,
        },
        ReportTelemetry::new(&subject, ReportExportFormat::Csv),
        permit,
    )?;
    let ctx = test_ctx(tenant);
    let runner = ClickHouseReportQueryRunner::new(ch, &ctx);
    execute_report(
        &recipe,
        &plan,
        &profiles,
        ReportExecutionContext {
            ctx: test_ctx(tenant),
        },
        &runner,
        sink,
    )
    .await?;

    let (path, _) = writer.await??.disarm()?;
    let csv = std::fs::read_to_string(&path)?;
    std::fs::remove_file(path)?;
    Ok(csv)
}

#[tokio::test]
#[ignore = "requires live ClickHouse; set INTEGRATION_TESTS_CLICKHOUSE_URL to enable"]
async fn a_report_export_holds_only_the_callers_tenant_rows() -> anyhow::Result<()> {
    let Some(ch) = client_or_skip() else {
        return Ok(());
    };
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let table = format!("report_neighbour_{}", tenant_a.simple());
    create_observation_table(
        &ch,
        &table,
        &[
            observation(tenant_a, TENANT_A_VALUE),
            observation(tenant_b, TENANT_B_VALUE),
        ],
    )
    .await?;

    let result = async {
        for (tenant, own) in [(tenant_a, TENANT_A_VALUE), (tenant_b, TENANT_B_VALUE)] {
            let csv = export_csv(&ch, tenant, &table).await?;
            let value = january_value(&csv)?;
            anyhow::ensure!(
                value.is_some_and(|value| (value - own).abs() < f64::EPSILON),
                "tenant {tenant} exports only its own value {own}, got {value:?}: {csv}"
            );
        }
        Ok(())
    }
    .await;

    let _ = ch
        .system_query(&format!("DROP TABLE IF EXISTS {table}"))
        .execute()
        .await;
    result
}
