mod chart;
mod description;
mod detail;
mod table;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use utoipa::ToSchema;

use super::{KindError, Reference};
use crate::v3::domain::datasets::Datasets;
use crate::v3::domain::definition::{DefinitionId, DefinitionKind, Lookup};
use crate::v3::domain::kinds::dataset::declaration::{BUCKET_COLUMN, Declaration};
use crate::v3::domain::kinds::metric::answerable::effective_clock;
use crate::v3::domain::kinds::metric::composite;
use crate::v3::domain::query::metric::Metric;
use crate::v3::domain::query::metric_query::{ColumnKind, ColumnShape, FieldLabel, MetricQuery};

pub(crate) use chart::SeriesNames;
use chart::{Chart, Values};
use description::{MAX_DESCRIPTION_CHARS, WidgetDescription};
use detail::{Detail, MOST_DETAILS, check_details};
pub(crate) use detail::{DetailsDiffer, detail_metrics, drilled_metrics, same_columns};
use table::TableColumn;

const FEWEST_STAGES: usize = 2;
const MOST_STAGES: usize = 12;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    dead_code,
    reason = "parsed only to refuse a comparison the renderer cannot draw"
)]
struct Compare {
    #[serde(default)]
    better: Better,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Better {
    #[default]
    Higher,
    Lower,
    Neutral,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ValueOf {
    #[default]
    Range,
    LastPeriod,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Stack {
    Percent,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    dead_code,
    reason = "parsed only to refuse a target that is not a number"
)]
struct Target {
    value: f64,
    #[serde(default)]
    label: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Tone {
    Success,
    Danger,
    Warning,
    Info,
    Neutral,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum SeriesColor {
    Tone(
        #[expect(
            dead_code,
            reason = "parsed only to tell a named tone from a hex colour"
        )]
        Tone,
    ),
    Hex(String),
}

impl SeriesColor {
    fn is_valid(&self) -> bool {
        match self {
            Self::Tone(_) => true,
            Self::Hex(hex) => hex.strip_prefix('#').is_some_and(|digits| {
                digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    X,
    Y,
    Label,
    Group,
    Series,
}

impl Role {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Label => "label",
            Self::Group => "group",
            Self::Series => "series",
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Widget {
    Table {
        metric: String,
        #[serde(default)]
        columns: Vec<TableColumn>,
        #[serde(default)]
        detail: Option<Detail>,
        #[serde(default)]
        #[expect(
            dead_code,
            reason = "parsed only to refuse a `row_numbers` that is not a flag"
        )]
        row_numbers: bool,
    },
    Line {
        metric: String,
        x: String,
        y: Values,
        #[serde(default)]
        series: Option<String>,
        #[serde(default)]
        compare: bool,
        #[serde(default)]
        #[expect(
            dead_code,
            reason = "parsed only to refuse a `labels` that is not a flag"
        )]
        labels: bool,
        #[serde(default)]
        #[expect(dead_code, reason = "parsed only to refuse a malformed target")]
        target: Option<Target>,
        #[serde(default)]
        detail: Option<Detail>,
    },
    Bar {
        metric: String,
        x: String,
        y: Values,
        #[serde(default)]
        series: Option<String>,
        #[serde(default)]
        compare: bool,
        #[serde(default)]
        #[expect(
            dead_code,
            reason = "parsed only to refuse a `labels` that is not a flag"
        )]
        labels: bool,
        #[serde(default)]
        #[expect(
            dead_code,
            reason = "parsed only to refuse a `horizontal` that is not a flag"
        )]
        horizontal: bool,
        #[serde(default)]
        stack: Option<Stack>,
        #[serde(default)]
        #[expect(dead_code, reason = "parsed only to refuse a malformed target")]
        target: Option<Target>,
        #[serde(default)]
        colors: BTreeMap<String, SeriesColor>,
        #[serde(default)]
        detail: Option<Detail>,
    },
    Area {
        metric: String,
        x: String,
        y: Values,
        #[serde(default)]
        series: Option<String>,
        #[serde(default)]
        compare: bool,
        #[serde(default)]
        #[expect(
            dead_code,
            reason = "parsed only to refuse a `labels` that is not a flag"
        )]
        labels: bool,
        #[serde(default)]
        #[expect(dead_code, reason = "parsed only to refuse a malformed target")]
        target: Option<Target>,
        #[serde(default)]
        detail: Option<Detail>,
    },
    Stat {
        metric: String,
        value: String,
        #[serde(default)]
        value_of: ValueOf,
        #[serde(default)]
        #[expect(dead_code, reason = "parsed only to refuse a malformed comparison")]
        compare: Option<Compare>,
        #[serde(default)]
        sparkline: bool,
        #[serde(default)]
        detail: Option<Detail>,
    },
    Pie {
        metric: String,
        label: String,
        value: String,
        #[serde(default)]
        #[expect(
            dead_code,
            reason = "parsed only to refuse a `labels` that is not a flag"
        )]
        labels: bool,
        #[serde(default)]
        detail: Option<Detail>,
    },
    Heatmap {
        metric: String,
        x: String,
        #[serde(default)]
        y: Option<String>,
        value: String,
        #[serde(default)]
        #[expect(
            dead_code,
            reason = "parsed only to refuse a `labels` that is not a flag"
        )]
        labels: bool,
        #[serde(default)]
        detail: Option<Detail>,
    },
    Funnel {
        metric: String,
        stages: Vec<String>,
        #[serde(default)]
        #[expect(
            dead_code,
            reason = "parsed only to refuse a `labels` that is not a flag"
        )]
        labels: bool,
        #[serde(default)]
        detail: Option<Detail>,
    },
    Treemap {
        metric: String,
        label: String,
        value: String,
        #[serde(default)]
        group: Option<String>,
        #[serde(default)]
        detail: Option<Detail>,
    },
    Scatter {
        metric: String,
        x: String,
        y: String,
        #[serde(default)]
        size: Option<String>,
        #[serde(default)]
        series: Option<String>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        detail: Option<Detail>,
    },
}

impl Widget {
    fn metric(&self) -> &str {
        match self {
            Self::Table { metric, .. }
            | Self::Line { metric, .. }
            | Self::Bar { metric, .. }
            | Self::Area { metric, .. }
            | Self::Stat { metric, .. }
            | Self::Pie { metric, .. }
            | Self::Heatmap { metric, .. }
            | Self::Funnel { metric, .. }
            | Self::Treemap { metric, .. }
            | Self::Scatter { metric, .. } => metric,
        }
    }

    fn detail(&self) -> Option<&Detail> {
        match self {
            Self::Table { detail, .. }
            | Self::Line { detail, .. }
            | Self::Bar { detail, .. }
            | Self::Area { detail, .. }
            | Self::Stat { detail, .. }
            | Self::Pie { detail, .. }
            | Self::Heatmap { detail, .. }
            | Self::Funnel { detail, .. }
            | Self::Treemap { detail, .. }
            | Self::Scatter { detail, .. } => detail.as_ref(),
        }
    }

    fn roles(&self) -> Vec<(Role, &str)> {
        match self {
            Self::Line { x, series, .. }
            | Self::Bar { x, series, .. }
            | Self::Area { x, series, .. } => {
                cast([(Role::X, Some(x)), (Role::Series, series.as_ref())])
            }
            Self::Heatmap { x, y, .. } => cast([(Role::X, Some(x)), (Role::Y, y.as_ref())]),
            Self::Pie { label, .. } => vec![(Role::Label, label.as_str())],
            Self::Treemap { label, group, .. } => {
                cast([(Role::Label, Some(label)), (Role::Group, group.as_ref())])
            }
            Self::Scatter {
                x,
                y,
                label,
                series,
                ..
            } => cast([
                (Role::X, Some(x)),
                (Role::Y, Some(y)),
                (Role::Label, label.as_ref()),
                (Role::Series, series.as_ref()),
            ]),
            Self::Table { .. } | Self::Stat { .. } | Self::Funnel { .. } => Vec::new(),
        }
    }

    fn columns(&self) -> Vec<&str> {
        match self {
            Self::Table { columns, .. } => columns.iter().flat_map(TableColumn::names).collect(),
            Self::Line { x, y, series, .. }
            | Self::Bar { x, y, series, .. }
            | Self::Area { x, y, series, .. } => {
                let mut drawn = vec![x.as_str()];
                drawn.extend(y.columns());
                drawn.extend(series.as_deref());
                drawn
            }
            Self::Stat { value, .. } => vec![value.as_str()],
            Self::Pie { label, value, .. } => vec![label.as_str(), value.as_str()],
            Self::Heatmap { x, y, value, .. } => present([Some(x), y.as_ref(), Some(value)]),
            Self::Funnel { stages, .. } => stages.iter().map(String::as_str).collect(),
            Self::Treemap {
                label,
                value,
                group,
                ..
            } => present([Some(label), Some(value), group.as_ref()]),
            Self::Scatter {
                x,
                y,
                size,
                series,
                label,
                ..
            } => present([
                Some(x),
                Some(y),
                size.as_ref(),
                series.as_ref(),
                label.as_ref(),
            ]),
        }
    }

    fn chart(&self) -> Option<Chart<'_>> {
        match self {
            Self::Line {
                x,
                y,
                series,
                compare,
                ..
            }
            | Self::Bar {
                x,
                y,
                series,
                compare,
                ..
            }
            | Self::Area {
                x,
                y,
                series,
                compare,
                ..
            } => Some(Chart {
                x,
                y,
                series: series.as_deref(),
                compare: *compare,
            }),
            Self::Table { .. }
            | Self::Stat { .. }
            | Self::Pie { .. }
            | Self::Heatmap { .. }
            | Self::Funnel { .. }
            | Self::Treemap { .. }
            | Self::Scatter { .. } => None,
        }
    }

    fn check_shape(&self) -> Result<(), WidgetError> {
        if let Some(chart) = self.chart() {
            chart.check_shape()?;
        }
        if let Self::Bar {
            stack: Some(Stack::Percent),
            series: None,
            ..
        } = self
        {
            return Err(WidgetError::StackWithoutSeries);
        }
        if let Self::Bar { colors, .. } = self
            && !colors.values().all(SeriesColor::is_valid)
        {
            return Err(WidgetError::SeriesColor);
        }
        if let Self::Heatmap { x, y: None, .. } = self
            && x != BUCKET_COLUMN
        {
            return Err(WidgetError::CalendarNotByBucket(x.clone()));
        }
        if let Self::Funnel { stages, .. } = self {
            check_stages(stages)?;
        }
        if let Self::Table { columns, .. } = self {
            table::check_shape(columns)?;
        }

        Ok(())
    }

    fn check_against(&self, metric: &Metric, clocked: bool) -> Result<(), WidgetError> {
        self.check_shape()?;
        if let Self::Stat {
            value_of: ValueOf::LastPeriod,
            ..
        } = self
        {
            if !clocked {
                return Err(WidgetError::PeriodsWithoutClock(self.metric().to_owned()));
            }
            if !metric.answers_one_row_per_bucket() {
                return Err(WidgetError::PeriodsOfManyRows(self.metric().to_owned()));
            }
        }
        if let Self::Stat {
            sparkline: true, ..
        } = self
        {
            if !clocked {
                return Err(WidgetError::SparklineWithoutClock(self.metric().to_owned()));
            }
            if !metric.answers_one_row_per_bucket() {
                return Err(WidgetError::StatSparklineOfManyRows(
                    self.metric().to_owned(),
                ));
            }
        }
        if self.chart().is_some_and(|chart| chart.compare) && !metric.answers_one_row_per_bucket() {
            return Err(WidgetError::CompareOfManyRows(self.metric().to_owned()));
        }

        let available = metric.column_names(clocked);

        if self.columns().is_empty() {
            return Err(WidgetError::NoColumns);
        }

        for column in self.columns() {
            if !available.iter().any(|name| name == column) {
                return Err(WidgetError::UnknownColumn {
                    column: column.to_owned(),
                    metric: self.metric().to_owned(),
                    available: available.join(", "),
                });
            }
        }
        if let Self::Table { columns, .. } = self {
            table::check_against(columns, self.metric(), metric, clocked)?;
        }
        if let Some(chart) = self.chart() {
            chart.check_names(&metric.labels())?;
        }

        Ok(())
    }

    fn check_kinds(&self, kinds: &[(String, ColumnKind)]) -> Result<(), WidgetError> {
        if let Self::Table { columns, .. } = self {
            return table::check_kinds(columns, self.metric(), kinds);
        }

        if let Some(chart) = self.chart() {
            return chart.check_kinds(kinds, self.metric());
        }

        let Self::Stat { metric, value, .. } = self else {
            return Ok(());
        };
        let Some((_, kind)) = kinds.iter().find(|(name, _)| name == value) else {
            return Ok(());
        };

        let kind = match kind {
            ColumnKind::Number => return Ok(()),
            ColumnKind::Text => "text",
            ColumnKind::Date => "a date",
        };

        Err(WidgetError::StatNotANumber {
            column: value.clone(),
            metric: metric.clone(),
            kind,
        })
    }

    // INVARIANT: a scatter with a `label` or a `series` points at a mark by those, as markPoint in
    // mark-point.ts does, so its detail needs no column for the measures on its axes.
    fn pointed_roles(&self) -> Vec<(Role, &str)> {
        let named = matches!(
            self,
            Self::Scatter { label, series, .. } if label.is_some() || series.is_some()
        );
        let roles = self.roles();
        if !named {
            return roles;
        }

        roles
            .into_iter()
            .filter(|(role, _)| matches!(role, Role::Label | Role::Series))
            .collect()
    }

    fn check_detail_against(
        &self,
        named: &str,
        detail: &MetricQuery,
        clocked: bool,
    ) -> Result<(), WidgetError> {
        let available = detail.column_names(clocked);

        for (_, column) in self.pointed_roles() {
            if !available.iter().any(|name| name == column) {
                return Err(WidgetError::DetailLacksColumn {
                    column: column.to_owned(),
                    detail: named.to_owned(),
                    available: available.join(", "),
                });
            }
        }

        Ok(())
    }
}

fn present<const N: usize>(named: [Option<&String>; N]) -> Vec<&str> {
    named.into_iter().flatten().map(String::as_str).collect()
}

fn cast<const N: usize>(named: [(Role, Option<&String>); N]) -> Vec<(Role, &str)> {
    named
        .into_iter()
        .filter_map(|(role, column)| Some((role, column?.as_str())))
        .collect()
}

fn check_stages(stages: &[String]) -> Result<(), WidgetError> {
    if !(FEWEST_STAGES..=MOST_STAGES).contains(&stages.len()) {
        return Err(WidgetError::FunnelStages(stages.len()));
    }

    for (index, stage) in stages.iter().enumerate() {
        if stages[..index].contains(stage) {
            return Err(WidgetError::RepeatedStage(stage.clone()));
        }
    }

    Ok(())
}

#[derive(Debug, Error)]
pub(crate) enum WidgetError {
    #[error("a table names the columns it draws; this one names none")]
    NoColumns,
    #[error(
        "a widget needs a metric, a type of `table`, `line`, `bar`, `area`, `stat`, `pie`, \
         `heatmap`, `funnel`, `treemap` or `scatter`, and the columns that type draws: columns \
         for a table, x and y for a line, bar, area or scatter, value for a stat, label and \
         value for a pie or a treemap, x and value for a heatmap, stages for a funnel; a \
         table column is a column name, {{\"column\": <name>, \"show\": \"sparkline\"}} or \
         {{\"column\": <name>, \"show\": \"progress\", \"of\": <column or number>}}; a \
         table numbers its rows, and `row_numbers: false` turns the numbers off; a \
         heatmap may add a `y` column, a treemap a `group` column, and a scatter `size`, \
         `series` and `label` columns; a bar may add a `series` column \
         to stack by; a bar, line, area, heatmap or funnel writes its values on the chart, \
         and `labels: false` turns them off; a pie shows the value and the share of each \
         slice in its legend, and `labels: false` leaves out the share; a line or an area may add a \
         `series` column to draw one line per value; a line, bar or area may add a `target` \
         of {{\"value\": <number>, \"label\": <text>}}; a bar may add `horizontal: true`, \
         `stack: \"percent\"`, and `colors` giving a series value one tone of `success`, \
         `danger`, `warning`, `info` or `neutral`, or a hex colour such as `#2F80ED`; a line, bar or area may name a list of 2 to 8 \
         number columns as `y`, one series each, in place of one column; a line, bar or area \
         with `x` of `bucket`, one `y` column and no `series` may add `compare: true` to draw \
         the period before as a dashed line; a stat may add `compare` with `better` of `higher`, `lower` \
         or `neutral`, `value_of` of `range` or `last_period`, and `sparkline: true`"
    )]
    Shape(#[from] serde_json::Error),
    #[error(
        "a widget `description` is 1 to {MAX_DESCRIPTION_CHARS} characters of text on one line"
    )]
    Description,
    #[error(
        "a stat with `value_of: \"last_period\"` reads its metric period by period, so the metric \
         needs a time source; `{0}` has none"
    )]
    PeriodsWithoutClock(String),
    #[error(
        "a stat with `value_of: \"last_period\"` reads one row for each period, so its metric \
         must aggregate its fields with no `group_by` other than `bucket` and no `limit`; `{0}` \
         does not"
    )]
    PeriodsOfManyRows(String),
    #[error(
        "a stat with `sparkline: true` draws one value for each period, so its metric must \
         aggregate its fields with no `group_by` other than `bucket` and no `limit`; `{0}` does \
         not"
    )]
    StatSparklineOfManyRows(String),
    #[error("a bar stacks to 100% by its `series` column; this one names no `series`")]
    StackWithoutSeries,
    #[error(
        "a `colors` value is one tone of `success`, `danger`, `warning`, `info` or `neutral`, or \
         a hex colour of `#` and six hex digits, such as `#2F80ED`"
    )]
    SeriesColor,
    #[error(
        "a line, bar or area draws a list of `y` columns, one series each, or one `y` column \
         split by `series`; this one names a list and a `series`"
    )]
    ValuesWithSeries,
    #[error("a list of `y` columns names 2 to 8 columns; this one names {0}")]
    ValueCount(usize),
    #[error("`{0}` is in the list of `y` columns twice; each column is one series, named once")]
    RepeatedValue(String),
    #[error(
        "a chart with `compare` draws the period before at the same bucket of its range, so its \
         `x` is `bucket`; this one names `{0}`"
    )]
    CompareNotByBucket(String),
    #[error(
        "a chart with `compare` draws one `y` column and no `series`, and the period before as \
         one more series"
    )]
    CompareSplit,
    #[error(
        "a chart with `compare` matches each period to the period before by one row each, so its \
         metric must aggregate its fields with no `group_by` other than `bucket` and no `limit`; \
         `{0}` does not"
    )]
    CompareOfManyRows(String),
    #[error(
        "the legend names each series of a chart once, and `{0}` names two; give one `y` column \
         another `label` in its metric"
    )]
    RepeatedSeriesName(String),
    #[error("a heatmap without `y` is a calendar, so its `x` is `bucket`; this one names `{0}`")]
    CalendarNotByBucket(String),
    #[error("a funnel draws 2 to 12 stages; this one names {0}")]
    FunnelStages(usize),
    #[error("`{0}` is a stage of this funnel twice; each stage is one column, named once")]
    RepeatedStage(String),
    #[error(
        "a sparkline draws its column bucket by bucket, so the metric needs a time source; \
         `{0}` has none"
    )]
    SparklineWithoutClock(String),
    #[error(
        "a sparkline reads every bucket of each row, and a `limit` cuts those rows, so its \
         metric names no `limit`; `{0}` does"
    )]
    SparklineOfLimitedRows(String),
    #[error(
        "a sparkline draws one value of each row for each bucket, so its column is an aggregated \
         field of a metric that groups its rows; `{column}` of metric `{metric}` is not"
    )]
    SparklineNotAggregated { column: String, metric: String },
    #[error(
        "a table with a sparkline draws one row for all the buckets of its range, so `bucket` \
         is not one of its columns"
    )]
    SparklineBesideBucket,
    #[error("a progress column draws its value against an `of` above 0")]
    ProgressMaximum,
    #[error(
        "`{column}` of metric `{metric}` is not a number, so a list of `y` columns, a sparkline \
         or a progress column cannot draw it"
    )]
    NotANumber { column: String, metric: String },
    #[error("`{column}` is not a column of metric `{metric}`; its columns are: {available}")]
    UnknownColumn {
        column: String,
        metric: String,
        available: String,
    },
    #[error(
        "a stat draws one number, and `{column}` of metric `{metric}` is {kind}; name a column \
         that is a number, or draw this column in a table"
    )]
    StatNotANumber {
        column: String,
        metric: String,
        kind: &'static str,
    },
    #[error("there is no metric named `{0}`")]
    NoMetric(String),
    #[error(
        "`{0}` combines other metrics and has no records of its own, so it cannot be a \
         widget's detail; name one of the metrics it combines"
    )]
    CompositeDetail(String),
    #[error(
        "`{column}` is not a column of the detail metric `{detail}`, so its rows could not be \
         narrowed to what this widget draws; the detail's columns are: {available}"
    )]
    DetailLacksColumn {
        column: String,
        detail: String,
        available: String,
    },
    #[error("a widget's `detail` names 1 to {MOST_DETAILS} metrics; this one names {0}")]
    DetailCount(usize),
    #[error("`{0}` is in the `detail` list twice; name each metric once")]
    RepeatedDetail(String),
    #[error(
        "the drilldown lists the rows of all `detail` metrics under one set of columns, so each \
         metric must answer the same columns in the same order, of the same kind and with the \
         same `percent`, `exact`, `unit` and currency; `{}` is different from `{}` at `{}`",
        .0.other,
        .0.first,
        .0.column
    )]
    DetailsDiffer(DetailsDiffer),
}

pub(crate) fn stored(body: &Value) -> Value {
    description::trimmed(body.clone())
}

pub(crate) async fn check(
    body: &Value,
    definitions: &dyn Lookup,
    datasets: &dyn Datasets,
) -> Result<(), KindError> {
    let widget: Widget =
        serde_json::from_value(body.clone()).map_err(|error| KindError::Widget(error.into()))?;
    WidgetDescription::of(body).map_err(KindError::Widget)?;

    let metric = stored_metric(widget.metric(), definitions).await?;
    let (dated, kinds) = match &metric {
        Metric::Query(query) => {
            let source = source_of(query, datasets).await?;
            let dated = source.clocked(query);
            (dated, source.kinds(query, dated))
        }
        Metric::Composite(combined) => {
            let children = composite::children(combined, definitions, datasets).await?;
            let dated = children.dated();
            (dated, Some(children.column_kinds(dated)))
        }
    };

    widget
        .check_against(&metric, dated)
        .map_err(KindError::Widget)?;

    if let Some(kinds) = kinds {
        widget.check_kinds(&kinds).map_err(KindError::Widget)?;
    }

    let Some(detail) = widget.detail() else {
        return Ok(());
    };

    check_details(&widget, detail.names(), definitions, datasets).await
}

async fn stored_metric(named: &str, definitions: &dyn Lookup) -> Result<Metric, KindError> {
    let name = DefinitionId::parse(named)
        .map_err(|_| KindError::Widget(WidgetError::NoMetric(named.to_owned())))?;

    let stored = definitions
        .get(DefinitionKind::Metric, &name)
        .await
        .map_err(KindError::Store)?
        .ok_or_else(|| KindError::Widget(WidgetError::NoMetric(named.to_owned())))?;

    Metric::parse(stored).map_err(|error| KindError::Widget(error.into()))
}

#[derive(Debug)]
enum Source {
    Table,
    Dataset(Declaration),
    UnreadyDataset,
}

async fn source_of(metric: &MetricQuery, datasets: &dyn Datasets) -> Result<Source, KindError> {
    let Some(named) = metric.dataset() else {
        return Ok(Source::Table);
    };

    let ready = crate::v3::domain::datasets::ready(datasets, named)
        .await
        .map_err(KindError::Datasets)?;

    Ok(ready.map_or(Source::UnreadyDataset, |ready| {
        Source::Dataset(ready.declaration)
    }))
}

impl Source {
    fn clocked(&self, metric: &MetricQuery) -> bool {
        match self {
            Self::Table => metric.has_clock().unwrap_or(false),
            Self::Dataset(declaration) => effective_clock(metric, declaration).is_some(),
            Self::UnreadyDataset => false,
        }
    }

    fn kinds(&self, metric: &MetricQuery, clocked: bool) -> Option<Vec<(String, ColumnKind)>> {
        match self {
            Self::Table => Some(metric.column_kinds(None, clocked)),
            Self::Dataset(declaration) => Some(metric.column_kinds(Some(declaration), clocked)),
            Self::UnreadyDataset => None,
        }
    }

    fn shapes(&self, metric: &MetricQuery, clocked: bool) -> Option<Vec<ColumnShape>> {
        match self {
            Self::Table => Some(metric.column_shapes(None, clocked)),
            Self::Dataset(declaration) => Some(metric.column_shapes(Some(declaration), clocked)),
            Self::UnreadyDataset => None,
        }
    }
}

const METRIC_KEYS: [&str; 2] = ["metric", "detail"];

pub(crate) fn drawn_metric(body: &Value) -> Option<&str> {
    body.get("metric")?.as_str()
}

pub(crate) fn roles(body: &Value) -> Vec<(Role, String)> {
    let Ok(widget) = Widget::deserialize(body) else {
        return Vec::new();
    };

    widget
        .roles()
        .into_iter()
        .map(|(role, column)| (role, column.to_owned()))
        .collect()
}

pub(crate) fn series_names(
    body: &Value,
    labels: &BTreeMap<String, FieldLabel>,
) -> Option<SeriesNames> {
    let widget = Widget::deserialize(body).ok()?;

    widget.chart()?.names(labels)
}

pub(crate) fn draws_trends(body: &Value) -> bool {
    let Ok(Widget::Table { columns, .. }) = Widget::deserialize(body) else {
        return false;
    };

    columns.iter().any(TableColumn::draws_a_sparkline)
}

pub(crate) fn refers_to(body: &Value) -> Vec<Reference> {
    let mut named = Vec::new();

    let drawn = drawn_metric(body).map(str::to_owned);
    for metric in drawn.into_iter().chain(detail_metrics(body)) {
        let reference = Reference::new(DefinitionKind::Metric, metric);
        if !named.contains(&reference) {
            named.push(reference);
        }
    }

    named
}

pub(crate) fn rename_reference(mut body: Value, from: &str, to: &str) -> Value {
    for key in METRIC_KEYS {
        let named = match body.get_mut(key) {
            Some(Value::Array(named)) => named.iter_mut().collect(),
            Some(named) => vec![named],
            None => Vec::new(),
        };
        for metric in named {
            if metric.as_str() == Some(from) {
                *metric = Value::String(to.to_owned());
            }
        }
    }

    body
}

#[cfg(test)]
mod tests;
