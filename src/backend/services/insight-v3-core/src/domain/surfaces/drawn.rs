use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use super::{CustomError, Surfaces, not_found};
use crate::domain::definition::{DefinitionId, DefinitionKind};
use crate::domain::kinds;
use crate::domain::kinds::dataset::declaration::BUCKET_COLUMN;
use crate::domain::kinds::metric::answerable::EffectiveClock;
use crate::domain::kinds::widget::{Role, SeriesNames};
use crate::domain::metric_run::RowCap;
use crate::domain::query::metric::Metric;
use crate::domain::query::metric_query::{CompiledQuery, Currency, FieldLabel, Unit};
use crate::domain::query::time_window::Grain;

#[derive(Debug, Serialize)]
pub(crate) struct DrawnWidget {
    id: String,
    name: String,
    body: Value,
    clock: Option<EffectiveClock>,
    detail_windowed: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    percents: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    units: BTreeMap<String, Unit>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    labels: BTreeMap<String, FieldLabel>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    currencies: BTreeMap<String, Currency>,
    records: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    top: Option<Top>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    orders_by_measure: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    grain: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    groups: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    series_names: Option<SeriesNames>,
}

#[derive(Debug, Serialize)]
struct Top {
    column: String,
    by: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    other: Option<String>,
}

#[derive(Debug, Default)]
struct DrawnReading {
    clock: Option<EffectiveClock>,
    compiled: Option<CompiledQuery>,
    labels: BTreeMap<String, FieldLabel>,
    top: Option<Top>,
    orders_by_measure: bool,
    groups: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    Drawn,
    Drilled,
}

#[derive(Debug)]
pub(crate) struct Drawn {
    pub(crate) metric: DefinitionId,
    pub(crate) roles: Vec<(Role, String)>,
    pub(crate) rows: RowCap,
}

impl Surfaces<'_> {
    pub(crate) async fn drawn_widgets(
        &self,
        dashboard: &DefinitionId,
    ) -> Result<Vec<DrawnWidget>, CustomError> {
        let body = self.dashboard_body(dashboard).await?;
        let mut drawn = Vec::new();

        for named in kinds::dashboard::drawn(&body) {
            let Ok(id) = DefinitionId::parse(&named) else {
                continue;
            };
            let Some(stored) = self
                .definitions
                .read(DefinitionKind::Widget, &id)
                .await
                .map_err(CustomError::Store)?
            else {
                continue;
            };
            let reading = self.drawn_reading(&named, &stored.body).await?;
            let detail = self.detail_of(&stored.body).await?;
            // SAFETY: a member learns only that the detail metric reads a window, never the name of its clock column.
            let detail_windowed = match &detail {
                Some(body) => self.clock_of(DefinitionKind::Metric, body).await.is_some(),
                None => false,
            };
            let records = self.has_records(&stored.body).await?;
            let (percents, units, currencies, grain) = reading
                .compiled
                .map(|compiled| {
                    (
                        compiled.percents().to_vec(),
                        compiled.units().clone(),
                        compiled.currencies().clone(),
                        compiled.grain().map(Grain::name),
                    )
                })
                .unwrap_or_default();
            let series_names = kinds::widget::series_names(&stored.body, &reading.labels);

            drawn.push(DrawnWidget {
                id: named,
                name: stored.name,
                body: stored.body,
                clock: reading.clock,
                detail_windowed,
                percents,
                units,
                labels: reading.labels,
                currencies,
                records,
                top: reading.top,
                orders_by_measure: reading.orders_by_measure,
                grain,
                groups: reading.groups,
                series_names,
            });
        }

        Ok(drawn)
    }

    pub(crate) async fn drawn_metric(
        &self,
        dashboard: &DefinitionId,
        widget: &DefinitionId,
        reading: Reading,
    ) -> Result<Drawn, CustomError> {
        let body = self.dashboard_body(dashboard).await?;
        let missing = || not_found(DefinitionKind::Widget, widget);
        if !kinds::dashboard::drawn(&body)
            .iter()
            .any(|named| named == widget.as_str())
        {
            return Err(missing());
        }

        let stored = self
            .definitions
            .get(DefinitionKind::Widget, widget)
            .await
            .map_err(CustomError::Store)?
            .ok_or_else(missing)?;
        let named = match reading {
            Reading::Drawn => kinds::widget::drawn_metric(&stored),
            Reading::Drilled => kinds::widget::drilled_metric(&stored),
        };

        let metric = named
            .and_then(|named| DefinitionId::parse(named).ok())
            .ok_or_else(|| CustomError::NotFound {
                kind: DefinitionKind::Metric,
                id: named.unwrap_or_default().to_owned(),
            })?;

        let rows = if kinds::widget::draws_trends(&stored) {
            RowCap::EachPeriod
        } else {
            RowCap::Default
        };

        Ok(Drawn {
            metric,
            roles: kinds::widget::roles(&stored),
            rows,
        })
    }

    async fn dashboard_body(&self, dashboard: &DefinitionId) -> Result<Value, CustomError> {
        self.seen(dashboard).await?;

        self.definitions
            .get(DefinitionKind::Dashboard, dashboard)
            .await
            .map_err(CustomError::Store)?
            .ok_or_else(|| not_found(DefinitionKind::Dashboard, dashboard))
    }

    async fn detail_of(&self, widget: &Value) -> Result<Option<Value>, CustomError> {
        let Some(detail) =
            kinds::widget::detail_metric(widget).and_then(|named| DefinitionId::parse(named).ok())
        else {
            return Ok(None);
        };

        self.definitions
            .get(DefinitionKind::Metric, &detail)
            .await
            .map_err(CustomError::Store)
    }

    // INVARIANT: the drilldown reads the metric that drilled_metric names, and a missing or composite metric has no records.
    async fn has_records(&self, widget: &Value) -> Result<bool, CustomError> {
        let Some(metric) =
            kinds::widget::drilled_metric(widget).and_then(|named| DefinitionId::parse(named).ok())
        else {
            return Ok(false);
        };
        let body = self
            .definitions
            .get(DefinitionKind::Metric, &metric)
            .await
            .map_err(CustomError::Store)?;

        Ok(body.is_some_and(|body| !Metric::combines(&body)))
    }

    async fn drawn_reading(
        &self,
        widget_id: &str,
        widget: &Value,
    ) -> Result<DrawnReading, CustomError> {
        let Some(metric) =
            kinds::widget::drawn_metric(widget).and_then(|named| DefinitionId::parse(named).ok())
        else {
            return Ok(DrawnReading::default());
        };
        let Some(body) = self
            .definitions
            .get(DefinitionKind::Metric, &metric)
            .await
            .map_err(CustomError::Store)?
        else {
            return Ok(DrawnReading::default());
        };

        let clock = self.clock_of(DefinitionKind::Metric, &body).await;
        let compiling =
            kinds::metric::compiled(&body, self.definitions, self.datasets, self.over).await;
        let compiled = match compiling {
            Ok(compiled) => Some(compiled),
            Err(error) => {
                tracing::warn!(
                    widget_id,
                    metric_id = metric.as_str(),
                    error_kind = error.kind(),
                    %error,
                    "the metric of a listed widget did not compile; the list omits its percents, units and currencies"
                );
                None
            }
        };
        let parsed = Metric::parse(body).ok();
        let labels = parsed.as_ref().map(Metric::labels).unwrap_or_default();
        let top = parsed
            .as_ref()
            .and_then(Metric::ranking)
            .map(|ranking| Top {
                column: ranking.column.to_owned(),
                by: ranking.by.to_owned(),
                other: ranking.other.map(str::to_owned),
            });
        let orders_by_measure = parsed.as_ref().is_some_and(Metric::orders_by_measure);
        let groups = parsed
            .as_ref()
            .map(|metric| {
                metric
                    .groups()
                    .iter()
                    .filter(|group| *group != BUCKET_COLUMN)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        Ok(DrawnReading {
            clock,
            compiled,
            labels,
            top,
            orders_by_measure,
            groups,
        })
    }
}
