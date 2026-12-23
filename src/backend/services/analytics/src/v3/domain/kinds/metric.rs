pub(crate) mod answerable;
pub(crate) mod composite;

use serde_json::Value;

use super::{KindError, Reference};
use crate::v3::domain::datasets::{self, Datasets};
use crate::v3::domain::definition::{DefinitionKind, Lookup};
use crate::v3::domain::kinds::metric::answerable::effective_clock;
use crate::v3::domain::query::composite::Composite;
use crate::v3::domain::query::metric::{COMBINE_KEY, Metric};
use crate::v3::domain::query::metric_query::TableEngine;
use crate::v3::domain::query::metric_query::over::Over;
use crate::v3::domain::query::metric_query::{
    CompiledQuery, MetricQuery, MetricQueryError, QueryScope,
};
use crate::v3::domain::query::time_window::Window;
use crate::v3::domain::violation::{Reason, Violation};

const WRITE_TIME_ENGINE: TableEngine = TableEngine::Other;

pub(crate) async fn check(
    body: &Value,
    definitions: &dyn Lookup,
    datasets: &dyn Datasets,
    over: CompileAgainst<'_>,
) -> Result<(), KindError> {
    match Metric::parse(body.clone()).map_err(KindError::Body)? {
        Metric::Query(query) => check_query(&query, datasets, over).await,
        Metric::Composite(composite) => {
            check_composite(&composite, definitions, datasets, over).await
        }
    }
}

async fn check_query(
    metric: &MetricQuery,
    datasets: &dyn Datasets,
    over: CompileAgainst<'_>,
) -> Result<(), KindError> {
    let Some(named) = metric.dataset() else {
        let dated = metric.has_clock().map_err(KindError::Compile)?;
        return validate_by_compiling(metric, over.people, None, dated);
    };
    if metric.addresses_a_relation() {
        return Err(KindError::Compile(MetricQueryError::AddressesARelation));
    }
    reaches_past_the_declaration(metric)?;
    metric.check_window().map_err(KindError::Compile)?;

    let Some(ready) = datasets::ready(datasets, named)
        .await
        .map_err(KindError::Datasets)?
    else {
        return Err(KindError::DatasetNotReady(named.to_owned()));
    };

    let violations = answerable::check(metric, &ready.declaration);
    if !violations.is_empty() {
        return Err(KindError::Unanswerable(violations));
    }

    let relation = Over {
        declaration: &ready.declaration,
        database: over.database,
        table: &ready.table,
    };
    let dated = effective_clock(metric, &ready.declaration).is_some();

    validate_by_compiling(metric, over.people, Some(relation), dated)
}

async fn check_composite(
    composite: &Composite,
    definitions: &dyn Lookup,
    datasets: &dyn Datasets,
    over: CompileAgainst<'_>,
) -> Result<(), KindError> {
    let children = composite::children(composite, definitions, datasets).await?;

    children
        .compile(composite, over.people, &Window::legacy(), over.database)
        .map_err(KindError::Composite)?;
    if children.dated() {
        children
            .compile(composite, over.people, &Window::EMPTY, over.database)
            .map_err(KindError::Composite)?;
    }

    Ok(())
}

pub(crate) async fn compiled(
    body: &Value,
    definitions: &dyn Lookup,
    datasets: &dyn Datasets,
    over: CompileAgainst<'_>,
) -> Result<CompiledQuery, KindError> {
    let query = match Metric::parse(body.clone()).map_err(KindError::Body)? {
        Metric::Query(query) => query,
        Metric::Composite(composite) => {
            let children = composite::children(&composite, definitions, datasets).await?;
            return children
                .compile(&composite, over.people, &Window::legacy(), over.database)
                .map_err(KindError::Composite);
        }
    };

    let Some(named) = query.dataset() else {
        query.check_table(over.people).map_err(KindError::Compile)?;
        return query
            .compile_window(over.people, &Window::legacy(), TableEngine::Other, None)
            .map_err(KindError::Compile);
    };
    let ready = datasets::ready(datasets, named)
        .await
        .map_err(KindError::Datasets)?
        .ok_or_else(|| KindError::DatasetNotReady(named.to_owned()))?;
    let relation = Over {
        declaration: &ready.declaration,
        database: over.database,
        table: &ready.table,
    };

    query
        .compile_over(over.people, &Window::legacy(), relation)
        .map_err(KindError::Compile)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CompileAgainst<'a> {
    pub(crate) database: &'a str,
    pub(crate) people: &'a QueryScope,
}

fn validate_by_compiling(
    metric: &MetricQuery,
    people: &QueryScope,
    over: Option<Over<'_>>,
    dated: bool,
) -> Result<(), KindError> {
    metric
        .compile_window(people, &Window::legacy(), WRITE_TIME_ENGINE, over)
        .map_err(KindError::Compile)?;

    if dated {
        compiles_windowed(metric, people, over)?;
    }

    Ok(())
}

fn compiles_windowed(
    metric: &MetricQuery,
    people: &QueryScope,
    over: Option<Over<'_>>,
) -> Result<(), KindError> {
    metric
        .compile_window(people, &Window::EMPTY, WRITE_TIME_ENGINE, over)
        .map_err(KindError::Compile)?;
    metric
        .undated_query(WRITE_TIME_ENGINE, over, people)
        .map_err(KindError::Compile)?;

    Ok(())
}

fn reaches_past_the_declaration(metric: &MetricQuery) -> Result<(), KindError> {
    let reached = metric.physical_references();
    if reached.is_empty() {
        return Ok(());
    }

    Err(KindError::Unanswerable(
        reached
            .into_iter()
            .map(|(at, key)| {
                let reason = if key == "person" {
                    "a metric over a dataset takes its people from the dataset: a field the \
                     dataset declares with `person` resolves to its person already, so leave \
                     out `person`, and declare `person` on the dataset field to resolve one it \
                     does not"
                        .to_owned()
                } else {
                    format!(
                        "a metric over a dataset names a declared `field`; \
                         `{key}` reads the record itself"
                    )
                };
                Violation::new(at, Reason::NotAdmissible, reason)
            })
            .collect(),
    ))
}

pub(crate) fn refers_to(body: &Value) -> Vec<Reference> {
    let Some(combined) = body.get(COMBINE_KEY).and_then(Value::as_object) else {
        return Vec::new();
    };

    let mut named = Vec::new();
    for metric in combined.values().filter_map(Value::as_str) {
        let reference = Reference::new(DefinitionKind::Metric, metric);
        if !named.contains(&reference) {
            named.push(reference);
        }
    }

    named
}

pub(crate) fn rename_reference(mut body: Value, from: &str, to: &str) -> Value {
    let Some(combined) = body.get_mut(COMBINE_KEY).and_then(Value::as_object_mut) else {
        return body;
    };
    for metric in combined.values_mut() {
        if metric.as_str() == Some(from) {
            *metric = Value::String(to.to_owned());
        }
    }

    body
}

pub(crate) fn reads_dataset(body: &Value) -> Option<String> {
    body.get("dataset")
        .and_then(Value::as_str)
        .map(str::to_owned)
}
