use serde::Deserialize;

use super::WidgetError;
use crate::v3::domain::kinds::dataset::declaration::BUCKET_COLUMN;
use crate::v3::domain::query::metric::Metric;
use crate::v3::domain::query::metric_query::ColumnKind;

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum TableColumn {
    Plain(String),
    Shown(Shown),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "show", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Shown {
    Sparkline { column: String },
    Progress { column: String, of: Of },
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum Of {
    Column(String),
    Maximum(f64),
}

impl TableColumn {
    pub(super) fn plain(&self) -> Option<&str> {
        match self {
            Self::Plain(column) => Some(column),
            Self::Shown(_) => None,
        }
    }

    pub(super) fn names(&self) -> Vec<&str> {
        match self {
            Self::Plain(column) => vec![column],
            Self::Shown(shown) => shown.numbers(),
        }
    }

    pub(super) fn draws_a_sparkline(&self) -> bool {
        self.sparkline().is_some()
    }

    fn sparkline(&self) -> Option<&str> {
        match self {
            Self::Shown(Shown::Sparkline { column }) => Some(column),
            Self::Plain(_) | Self::Shown(Shown::Progress { .. }) => None,
        }
    }
}

impl Shown {
    fn numbers(&self) -> Vec<&str> {
        match self {
            Self::Progress {
                column,
                of: Of::Column(target),
            } => vec![column, target],
            Self::Sparkline { column }
            | Self::Progress {
                column,
                of: Of::Maximum(_),
            } => vec![column],
        }
    }
}

pub(super) fn check_shape(columns: &[TableColumn]) -> Result<(), WidgetError> {
    for column in columns {
        if let TableColumn::Shown(Shown::Progress {
            of: Of::Maximum(maximum),
            ..
        }) = column
            && *maximum <= 0.0
        {
            return Err(WidgetError::ProgressMaximum);
        }
    }

    let folds = columns.iter().any(TableColumn::draws_a_sparkline);
    if folds
        && columns
            .iter()
            .any(|column| column.plain() == Some(BUCKET_COLUMN))
    {
        return Err(WidgetError::SparklineBesideBucket);
    }

    Ok(())
}

pub(super) fn check_against(
    columns: &[TableColumn],
    named: &str,
    metric: &Metric,
    clocked: bool,
) -> Result<(), WidgetError> {
    if !columns.iter().any(TableColumn::draws_a_sparkline) {
        return Ok(());
    }
    if !clocked {
        return Err(WidgetError::SparklineWithoutClock(named.to_owned()));
    }
    if metric.names_a_limit() {
        return Err(WidgetError::SparklineOfLimitedRows(named.to_owned()));
    }
    if let Some(column) = columns
        .iter()
        .filter_map(TableColumn::sparkline)
        .find(|column| !metric.aggregates(column))
    {
        return Err(WidgetError::SparklineNotAggregated {
            column: column.to_owned(),
            metric: named.to_owned(),
        });
    }

    Ok(())
}

pub(super) fn check_kinds(
    columns: &[TableColumn],
    named: &str,
    kinds: &[(String, ColumnKind)],
) -> Result<(), WidgetError> {
    let kind_of = |column: &str| {
        kinds
            .iter()
            .find(|(name, _)| name == column)
            .map(|(_, kind)| *kind)
    };

    for shown in columns.iter().filter_map(|column| match column {
        TableColumn::Shown(shown) => Some(shown),
        TableColumn::Plain(_) => None,
    }) {
        for column in shown.numbers() {
            if kind_of(column) != Some(ColumnKind::Number) {
                return Err(WidgetError::NotANumber {
                    column: column.to_owned(),
                    metric: named.to_owned(),
                });
            }
        }
    }

    Ok(())
}
