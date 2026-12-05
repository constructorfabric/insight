use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

use super::datasets::{self, Datasets};
use super::definition::{DefinitionId, DefinitionKind, Definitions, StoredDefinition};
use super::kinds::dataset::declaration::{BUCKET_COLUMN, Declaration};
use super::kinds::metric::answerable::{self, EffectiveClock};
use super::kinds::metric::composite::{self, Children};
use super::query::composite::{Composite, CompositeError};
use super::query::metric::Metric;
use super::query::metric_query::over::Over;
use super::query::metric_query::{
    ColumnKind, CompiledQuery, FieldLabel, MetricQuery, MetricQueryError, MetricRunner, People,
    RunPeriods, RunResult, rows_each_period,
};
use super::query::time_window::{Grain, Window, WindowRequest, moment};
use super::query::undated::UndatedCount;
use super::record_link::{RecordLinks, RecordRelation};
use super::surfaces::CustomError;
use crate::domain::query::metric_query::TableEngine;

const DATE_CHARS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowCap {
    Default,
    EachPeriod,
}

impl RowCap {
    fn over(
        self,
        request: &WindowRequest,
        now: DateTime<Utc>,
        pinned: Option<Grain>,
    ) -> Result<Option<u32>, CustomError> {
        match self {
            Self::Default => Ok(None),
            Self::EachPeriod => Ok(rows_each_period(
                &MetricRuns::resolve(request, now)?.grained(pinned),
            )),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Prepared {
    pub(crate) compiled: CompiledQuery,
    pub(crate) kinds: Vec<(String, ColumnKind)>,
    pub(crate) labels: BTreeMap<String, FieldLabel>,
    pub(crate) own_order: Option<(String, bool)>,
    pub(crate) source: Source,
    pub(crate) body: serde_json::Value,
    pub(crate) relation: Option<RecordRelation>,
}

#[derive(Debug)]
pub(crate) struct Columns {
    pub(crate) kinds: Vec<(String, ColumnKind)>,
    pub(crate) groups: Vec<String>,
    pub(crate) imposed_limit: Option<usize>,
}

#[derive(Debug)]
pub(crate) struct NamedRun {
    pub(crate) result: RunResult,
    pub(crate) columns: Columns,
    pub(crate) name: String,
}

#[derive(Debug)]
pub(crate) enum Source {
    Table {
        database: Option<String>,
        table: String,
    },
    Dataset {
        table: String,
    },
}

#[derive(Debug)]
pub(crate) struct Reading {
    engine: TableEngine,
    dataset: Option<(Declaration, String)>,
}

impl Reading {
    pub(crate) fn declaration(&self) -> Option<&Declaration> {
        self.dataset.as_ref().map(|(declaration, _)| declaration)
    }

    pub(crate) fn source(&self, metric: &MetricQuery) -> Source {
        match &self.dataset {
            Some((_, table)) => Source::Dataset {
                table: table.clone(),
            },
            None => Source::Table {
                database: metric.database().map(str::to_owned),
                table: metric.table_name().to_owned(),
            },
        }
    }
}

#[derive(Debug)]
pub(crate) struct MetricRuns<'a> {
    definitions: &'a dyn Definitions,
    metrics: &'a MetricRunner,
    datasets: &'a dyn Datasets,
    datasets_database: &'a str,
}

impl<'a> MetricRuns<'a> {
    pub(crate) fn new(
        definitions: &'a dyn Definitions,
        metrics: &'a MetricRunner,
        datasets: &'a dyn Datasets,
        datasets_database: &'a str,
    ) -> Self {
        Self {
            definitions,
            metrics,
            datasets,
            datasets_database,
        }
    }

    pub(crate) fn resolve(
        request: &WindowRequest,
        now: DateTime<Utc>,
    ) -> Result<Window, CustomError> {
        request
            .resolve(now)
            .map_err(|error| CustomError::Compile(error.into()))
    }

    fn over_of<'d>(&'d self, declaration: &'d Declaration, table: &'d str) -> Over<'d> {
        Over {
            declaration,
            database: self.datasets_database,
            table,
        }
    }

    async fn body_of(&self, id: &DefinitionId) -> Result<serde_json::Value, CustomError> {
        self.definitions
            .get(DefinitionKind::Metric, id)
            .await
            .map_err(CustomError::Store)?
            .ok_or_else(|| missing_metric(id))
    }

    pub(crate) async fn grain_of(&self, id: &DefinitionId) -> Result<Option<Grain>, CustomError> {
        Ok(match self.metric_of(id).await? {
            Metric::Query(query) => query.pinned_grain(),
            Metric::Composite(composite) => self.children_of(&composite).await?.grain(),
        })
    }

    async fn metric_of(&self, id: &DefinitionId) -> Result<Metric, CustomError> {
        Metric::parse(self.body_of(id).await?).map_err(CustomError::Body)
    }

    async fn children_of(&self, composite: &Composite) -> Result<Children, CustomError> {
        composite::children(composite, self.definitions, self.datasets)
            .await
            .map_err(CustomError::from)
    }

    async fn stored_of(&self, id: &DefinitionId) -> Result<StoredDefinition, CustomError> {
        self.definitions
            .read(DefinitionKind::Metric, id)
            .await
            .map_err(CustomError::Store)?
            .ok_or_else(|| missing_metric(id))
    }

    pub(crate) async fn columns(&self, name: &DefinitionId) -> Result<Columns, CustomError> {
        let metric = self.metric_of(name).await?;

        let kinds = match &metric {
            Metric::Query(query) => self.query_kinds(query).await?,
            Metric::Composite(composite) => self.children_of(composite).await?.column_kinds(false),
        };

        Ok(columns_of(&metric, kinds))
    }

    async fn query_kinds(
        &self,
        query: &MetricQuery,
    ) -> Result<Vec<(String, ColumnKind)>, CustomError> {
        let Some(named) = query.dataset() else {
            query.check_table().map_err(CustomError::Compile)?;
            return Ok(query.column_kinds(None, false));
        };
        let (declaration, _) = self.ready_dataset(named).await?;

        Ok(query.column_kinds(Some(&declaration), false))
    }

    pub(crate) async fn run_named(
        &self,
        id: &DefinitionId,
        request: &WindowRequest,
    ) -> Result<NamedRun, CustomError> {
        let stored = self.stored_of(id).await?;
        let metric = Metric::parse(stored.body).map_err(CustomError::Body)?;

        let (result, kinds) = match &metric {
            Metric::Query(query) => self.run_query_named(query, request).await?,
            Metric::Composite(composite) => {
                let children = self.children_of(composite).await?;
                let kinds = children.column_kinds(false);
                (
                    self.run_composite(composite, children, request, Utc::now())
                        .await?,
                    kinds,
                )
            }
        };

        Ok(NamedRun {
            result,
            columns: columns_of(&metric, kinds),
            name: stored.name,
        })
    }

    async fn run_query_named(
        &self,
        query: &MetricQuery,
        request: &WindowRequest,
    ) -> Result<(RunResult, Vec<(String, ColumnKind)>), CustomError> {
        let Some(named) = query.dataset() else {
            let result = self.run_over_table(query, request, Utc::now()).await?;
            return Ok((result, query.column_kinds(None, false)));
        };
        let (declaration, table) = self.ready_dataset(named).await?;
        let result = self
            .run_over_ready_dataset(query, &declaration, &table, request, Utc::now())
            .await?;

        Ok((result, query.column_kinds(Some(&declaration), false)))
    }

    pub(crate) async fn run(
        &self,
        name: &DefinitionId,
        request: &WindowRequest,
    ) -> Result<RunResult, CustomError> {
        self.run_within(name, request, RowCap::Default).await
    }

    pub(crate) async fn run_within(
        &self,
        name: &DefinitionId,
        request: &WindowRequest,
        rows: RowCap,
    ) -> Result<RunResult, CustomError> {
        let now = Utc::now();
        let metric = self.metric_of(name).await?;

        let mut metric = match metric {
            Metric::Query(query) => query,
            Metric::Composite(mut composite) => {
                let children = self.children_of(&composite).await?;
                let cap = rows.over(request, now, children.grain())?;
                if let Some(cap) = cap.filter(|_| !composite.names_a_limit()) {
                    composite.read_up_to(cap);
                }
                return self.run_composite(&composite, children, request, now).await;
            }
        };
        let cap = rows.over(request, now, metric.pinned_grain())?;
        if let Some(cap) = cap.filter(|_| !metric.names_a_limit()) {
            metric.read_up_to(cap);
        }

        let Some(named) = metric.dataset() else {
            return self.run_over_table(&metric, request, now).await;
        };

        self.run_over_dataset(&metric, named, request, now).await
    }

    pub(crate) async fn prepare(
        &self,
        name: &DefinitionId,
        window: &Window,
        links: &RecordLinks,
    ) -> Result<Prepared, CustomError> {
        let body = self.body_of(name).await?;
        let metric = match Metric::parse(body.clone()).map_err(CustomError::Body)? {
            Metric::Query(query) => query,
            Metric::Composite(_) => return Err(CustomError::Composite(CompositeError::NoRecords)),
        };
        let own_order = metric
            .own_order()
            .map(|(field, descending)| (field.to_owned(), descending));

        let Some(named) = metric.dataset() else {
            metric.check_table().map_err(CustomError::Compile)?;
            let engine = self
                .metrics
                .engine_of(metric.database(), metric.table_name())
                .await
                .map_err(CustomError::Run)?;
            let relation = links
                .relation_of(metric.database(), metric.table_name())
                .filter(|_| !metric.groups_its_rows());
            let carried = relation.map(RecordRelation::keys).unwrap_or_default();
            let compiled = metric
                .compile_paged(self.metrics.people(), window, engine, None, &carried)
                .map_err(CustomError::Compile)?;
            let bucketed = window.grain().is_some() && metric.has_clock().unwrap_or(false);

            return Ok(Prepared {
                kinds: metric.column_kinds(None, bucketed),
                labels: metric.labels(),
                compiled,
                own_order,
                source: Source::Table {
                    database: metric.database().map(str::to_owned),
                    table: metric.table_name().to_owned(),
                },
                body,
                relation,
            });
        };

        let (declaration, table) = self.ready_dataset(named).await?;
        let over = self.over_of(&declaration, &table);
        let compiled = metric
            .compile_paged(
                self.metrics.people(),
                window,
                TableEngine::Other,
                Some(over),
                &[],
            )
            .map_err(CustomError::Compile)?;
        let bucketed = window.grain().is_some()
            && answerable::effective_clock(&metric, &declaration).is_some();

        Ok(Prepared {
            kinds: metric.column_kinds(Some(&declaration), bucketed),
            labels: metric.labels(),
            compiled,
            own_order,
            source: Source::Dataset { table },
            body,
            relation: None,
        })
    }

    async fn run_composite(
        &self,
        composite: &Composite,
        mut children: Children,
        request: &WindowRequest,
        now: DateTime<Utc>,
    ) -> Result<RunResult, CustomError> {
        let window = Self::resolve(request, now)?.grained(children.grain());
        children
            .read_engines(self.metrics)
            .await
            .map_err(CustomError::Run)?;
        let compiled = children
            .compile(
                composite,
                self.metrics.people(),
                &window,
                self.datasets_database,
            )
            .map_err(CustomError::Composite)?;

        let mut result = self
            .metrics
            .run(&compiled)
            .await
            .map_err(CustomError::Run)?;
        result.clock = children.clock();
        result.reached_limit |= reached(composite.imposed_limit(), &result);
        bucketed(
            &window,
            now,
            &mut result,
            composite.answers_one_row_per_bucket(),
        );

        Ok(result)
    }

    async fn run_over_table(
        &self,
        metric: &MetricQuery,
        request: &WindowRequest,
        now: DateTime<Utc>,
    ) -> Result<RunResult, CustomError> {
        metric.check_table().map_err(CustomError::Compile)?;

        let engine = self
            .metrics
            .engine_of(metric.database(), metric.table_name())
            .await
            .map_err(CustomError::Run)?;
        let window = Self::resolve(request, now)?.grained(metric.pinned_grain());
        let compiled = metric
            .compile_window(self.metrics.people(), &window, engine, None)
            .map_err(CustomError::Compile)?;

        let mut result = self
            .counted(metric, &compiled, request.is_ranged(), engine, None)
            .await?;
        result.clock = EffectiveClock::of_table(metric);
        result.reached_limit |= reached(metric.imposed_limit(), &result);
        bucketed(
            &window,
            now,
            &mut result,
            metric.answers_one_row_per_bucket(),
        );

        Ok(result)
    }

    async fn counted(
        &self,
        metric: &MetricQuery,
        compiled: &CompiledQuery,
        ranged: bool,
        engine: TableEngine,
        over: Option<Over<'_>>,
    ) -> Result<RunResult, CustomError> {
        let rows = async { self.metrics.run(compiled).await.map_err(CustomError::Run) };
        if !ranged {
            return rows.await;
        }

        let (mut result, undated) = tokio::try_join!(rows, self.undated_of(metric, engine, over))?;
        result.undated = Some(undated.count());

        Ok(result)
    }

    async fn run_over_dataset(
        &self,
        metric: &MetricQuery,
        named: &str,
        request: &WindowRequest,
        now: DateTime<Utc>,
    ) -> Result<RunResult, CustomError> {
        let (declaration, table) = self.ready_dataset(named).await?;

        self.run_over_ready_dataset(metric, &declaration, &table, request, now)
            .await
    }

    async fn run_over_ready_dataset(
        &self,
        metric: &MetricQuery,
        declaration: &Declaration,
        table: &str,
        request: &WindowRequest,
        now: DateTime<Utc>,
    ) -> Result<RunResult, CustomError> {
        let over = self.over_of(declaration, table);

        let window = Self::resolve(request, now)?.grained(metric.pinned_grain());
        let compiled = metric
            .compile_over(self.metrics.people(), &window, over)
            .map_err(CustomError::Compile)?;

        let mut result = self
            .counted(
                metric,
                &compiled,
                request.is_ranged(),
                TableEngine::Other,
                Some(over),
            )
            .await?;
        result.clock = EffectiveClock::of(metric, declaration);
        result.reached_limit |= reached(metric.imposed_limit(), &result);
        bucketed(
            &window,
            now,
            &mut result,
            metric.answers_one_row_per_bucket(),
        );

        Ok(result)
    }

    pub(crate) async fn answer(&self, metric: &MetricQuery) -> Result<RunResult, CustomError> {
        let Some(named) = metric.dataset() else {
            let unranged = WindowRequest::parse(None, None)
                .map_err(|error| CustomError::Compile(error.into()))?;

            return self.run_over_table(metric, &unranged, Utc::now()).await;
        };
        let (declaration, table) = self.ready_dataset(named).await?;

        let violations = answerable::check(metric, &declaration);
        if !violations.is_empty() {
            return Err(CustomError::Unanswerable(violations));
        }

        let over = self.over_of(&declaration, &table);

        let compiled = metric
            .compile_over(self.metrics.people(), &Window::legacy(), over)
            .map_err(CustomError::Compile)?;

        let mut result = self
            .metrics
            .run(&compiled)
            .await
            .map_err(CustomError::Run)?;
        result.clock = EffectiveClock::of(metric, &declaration);

        Ok(result)
    }

    pub(crate) async fn declaration_of(
        &self,
        metric: &MetricQuery,
    ) -> Result<Option<Declaration>, CustomError> {
        let Some(named) = metric.dataset() else {
            return Ok(None);
        };
        let (declaration, _) = self.ready_dataset(named).await?;

        Ok(Some(declaration))
    }

    pub(crate) async fn reading(&self, metric: &MetricQuery) -> Result<Reading, CustomError> {
        let Some(named) = metric.dataset() else {
            metric.check_table().map_err(CustomError::Compile)?;
            let engine = self
                .metrics
                .engine_of(metric.database(), metric.table_name())
                .await
                .map_err(CustomError::Run)?;

            return Ok(Reading {
                engine,
                dataset: None,
            });
        };
        let dataset = self.ready_dataset(named).await?;

        Ok(Reading {
            engine: TableEngine::Other,
            dataset: Some(dataset),
        })
    }

    pub(crate) async fn run_read(
        &self,
        reading: &Reading,
        compile: impl FnOnce(
            &People,
            TableEngine,
            Option<Over<'_>>,
        ) -> Result<CompiledQuery, MetricQueryError>,
    ) -> Result<RunResult, CustomError> {
        let compiled = self.compile_read(reading, compile)?;

        self.metrics.run(&compiled).await.map_err(CustomError::Run)
    }

    pub(crate) fn compile_read(
        &self,
        reading: &Reading,
        compile: impl FnOnce(
            &People,
            TableEngine,
            Option<Over<'_>>,
        ) -> Result<CompiledQuery, MetricQueryError>,
    ) -> Result<CompiledQuery, CustomError> {
        let over = reading
            .dataset
            .as_ref()
            .map(|(declaration, table)| self.over_of(declaration, table));

        compile(self.metrics.people(), reading.engine, over).map_err(CustomError::Compile)
    }

    async fn ready_dataset(&self, named: &str) -> Result<(Declaration, String), CustomError> {
        let ready = datasets::ready(self.datasets, named)
            .await
            .map_err(CustomError::Datasets)?
            .ok_or_else(|| CustomError::DatasetNotReady(named.to_owned()))?;

        Ok((ready.declaration, ready.table))
    }

    async fn undated_of(
        &self,
        metric: &MetricQuery,
        engine: TableEngine,
        over: Option<Over<'_>>,
    ) -> Result<UndatedCount, CustomError> {
        let Some(query) = metric
            .undated_query(engine, over)
            .map_err(CustomError::Compile)?
        else {
            return Ok(UndatedCount::default());
        };

        self.metrics.undated(&query).await.map_err(CustomError::Run)
    }
}

fn missing_metric(id: &DefinitionId) -> CustomError {
    CustomError::NotFound {
        kind: DefinitionKind::Metric,
        id: id.as_str().to_owned(),
    }
}

// INVARIANT: periods find their rows by the bucket each row holds, so they read the buckets before the opening one takes its label.
fn bucketed(window: &Window, now: DateTime<Utc>, result: &mut RunResult, one_row_per_period: bool) {
    result.periods = periods_of(window, now, result, one_row_per_period);
    label_opening_bucket(window, result);
}

fn periods_of(
    window: &Window,
    now: DateTime<Utc>,
    result: &RunResult,
    one_row_per_period: bool,
) -> Option<RunPeriods> {
    let at = result
        .columns
        .iter()
        .position(|column| column == BUCKET_COLUMN)?;
    let buckets: Vec<Option<DateTime<Utc>>> = result
        .rows
        .iter()
        .map(|row| row.get(at)?.as_str().and_then(moment))
        .collect();

    let periods = window.periods(now, &buckets)?;

    Some(RunPeriods::of(periods, one_row_per_period))
}

fn label_opening_bucket(window: &Window, result: &mut RunResult) {
    let Some(at) = result
        .columns
        .iter()
        .position(|column| column == BUCKET_COLUMN)
    else {
        return;
    };

    for row in &mut result.rows {
        let Some(serde_json::Value::String(text)) = row.get_mut(at) else {
            continue;
        };
        let Some(bucket) = moment(text) else {
            continue;
        };
        let label = window.label_of(bucket);
        if label != bucket && text.is_char_boundary(DATE_CHARS) {
            text.replace_range(..DATE_CHARS, &label.format("%Y-%m-%d").to_string());
        }
    }
}

fn reached(imposed_limit: Option<u32>, result: &RunResult) -> bool {
    imposed_limit
        .and_then(|limit| usize::try_from(limit).ok())
        .is_some_and(|limit| result.rows.len() >= limit)
}

fn columns_of(metric: &Metric, kinds: Vec<(String, ColumnKind)>) -> Columns {
    Columns {
        kinds,
        groups: metric.groups().to_vec(),
        imposed_limit: metric
            .imposed_limit()
            .and_then(|limit| usize::try_from(limit).ok()),
    }
}

#[cfg(test)]
mod tests;
