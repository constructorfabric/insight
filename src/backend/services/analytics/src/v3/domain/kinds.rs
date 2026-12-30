pub(crate) mod dashboard;
pub(crate) mod dataset;
pub(crate) mod metric;
pub(crate) mod widget;

use serde_json::Value;
use thiserror::Error;

use widget::WidgetError;

use crate::v3::domain::datasets::Datasets;
use crate::v3::domain::definition::{DefinitionKind, DefinitionStoreError, Lookup};
use crate::v3::domain::query::composite::CompositeError;
use crate::v3::domain::query::metric_query::MetricQueryError;
use crate::v3::domain::query::time_window::WindowError;
use crate::v3::domain::violation::Violation;

const PLACEHOLDER_SENTINEL: char = '\u{1}';

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Reference {
    pub(crate) kind: DefinitionKind,
    pub(crate) id: String,
}

impl Reference {
    pub(crate) fn new(kind: DefinitionKind, id: impl Into<String>) -> Self {
        Self {
            kind,
            id: id.into(),
        }
    }
}

#[derive(Debug, Error)]
pub(crate) enum KindError {
    #[error(transparent)]
    Widget(WidgetError),
    #[error("definition body is not valid: {0}")]
    Body(serde_json::Error),
    #[error(transparent)]
    Compile(MetricQueryError),
    #[error(transparent)]
    Composite(CompositeError),
    #[error("dashboard time range: {0}")]
    Range(WindowError),
    #[error(transparent)]
    Store(DefinitionStoreError),
    #[error("no dataset named `{0}` is ready to be read")]
    DatasetNotReady(String),
    #[error(transparent)]
    Datasets(crate::v3::domain::datasets::DatasetStoreError),
    #[error("this dataset cannot answer that metric - {}", crate::v3::domain::violation::said(.0))]
    Unanswerable(Vec<Violation>),
}

impl KindError {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Widget(_) => "widget",
            Self::Body(_) => "body",
            Self::Compile(_) => "compile",
            Self::Composite(_) => "composite",
            Self::Range(_) => "range",
            Self::Store(_) => "store",
            Self::DatasetNotReady(_) => "dataset_not_ready",
            Self::Datasets(_) => "datasets",
            Self::Unanswerable(_) => "unanswerable",
        }
    }
}

pub(crate) async fn check(
    kind: DefinitionKind,
    body: &Value,
    definitions: &dyn Lookup,
    datasets: &dyn Datasets,
    over: metric::CompileAgainst<'_>,
) -> Result<(), KindError> {
    match kind {
        DefinitionKind::Metric => metric::check(body, definitions, datasets, over).await,
        DefinitionKind::Widget => widget::check(body, definitions, datasets).await,
        DefinitionKind::Dashboard => dashboard::check(body),
    }
}

pub(crate) fn stored(kind: DefinitionKind, body: &Value) -> Value {
    match kind {
        DefinitionKind::Widget => widget::stored(body),
        DefinitionKind::Metric | DefinitionKind::Dashboard => body.clone(),
    }
}

pub(crate) fn refers_to(kind: DefinitionKind, body: &Value) -> Vec<Reference> {
    match kind {
        DefinitionKind::Metric => metric::refers_to(body),
        DefinitionKind::Widget => widget::refers_to(body),
        DefinitionKind::Dashboard => dashboard::refers_to(body),
    }
}

pub(crate) fn rename_reference(kind: DefinitionKind, body: Value, from: &str, to: &str) -> Value {
    match kind {
        DefinitionKind::Metric => metric::rename_reference(body, from, to),
        DefinitionKind::Widget => widget::rename_reference(body, from, to),
        DefinitionKind::Dashboard => dashboard::rename_reference(body, from, to),
    }
}

pub(crate) fn rename_references(
    kind: DefinitionKind,
    body: Value,
    pairs: &[(&str, &str)],
) -> Value {
    let placeholder = |place: usize| format!("{PLACEHOLDER_SENTINEL}{place}");

    let parked = pairs
        .iter()
        .enumerate()
        .fold(body, |body, (place, (from, _))| {
            rename_reference(kind, body, from, &placeholder(place))
        });

    pairs
        .iter()
        .enumerate()
        .fold(parked, |body, (place, (_, to))| {
            rename_reference(kind, body, &placeholder(place), to)
        })
}

pub(crate) fn referred_to_by(kind: DefinitionKind) -> &'static [DefinitionKind] {
    match kind {
        DefinitionKind::Metric => &[DefinitionKind::Widget, DefinitionKind::Metric],
        DefinitionKind::Widget => &[DefinitionKind::Dashboard],
        DefinitionKind::Dashboard => &[],
    }
}

#[cfg(test)]
mod tests;
