use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use super::{CustomError, Surfaces, not_found};
use crate::v3::domain::definition::{DefinitionId, DefinitionKind};
use crate::v3::domain::kinds;
use crate::v3::domain::kinds::dataset::declaration::BUCKET_COLUMN;
use crate::v3::domain::kinds::metric::answerable::EffectiveClock;
use crate::v3::domain::kinds::widget::{Role, SeriesNames};
use crate::v3::domain::metric_run::{Drilled, RowCap};
use crate::v3::domain::query::metric::Metric;
use crate::v3::domain::query::metric_query::{CompiledQuery, Currency, FieldLabel, Unit};
use crate::v3::domain::query::time_window::Grain;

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

#[derive(Debug)]
pub(crate) struct Drawn {
    pub(crate) metric: DefinitionId,
    pub(crate) rows: RowCap,
}

#[derive(Debug)]
pub(crate) struct DrilledWidget {
    pub(crate) metrics: Drilled,
    pub(crate) drawn: DefinitionId,
    pub(crate) roles: Vec<(Role, String)>,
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
            let detailed = !kinds::widget::detail_metrics(&stored.body).is_empty();
            let drilled = self
                .metric_bodies(&kinds::widget::drilled_metrics(&stored.body))
                .await?;
            let detail_windowed = match &drilled {
                Some(bodies) if detailed => self.all_windowed(bodies).await,
                _ => false,
            };
            let records = drilled.is_some_and(|bodies| !bodies.iter().any(Metric::combines));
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
    ) -> Result<Drawn, CustomError> {
        let stored = self.widget_on(dashboard, widget).await?;
        let metric = metric_id(kinds::widget::drawn_metric(&stored).unwrap_or_default())?;

        let rows = if kinds::widget::draws_trends(&stored) {
            RowCap::EachPeriod
        } else {
            RowCap::Default
        };

        Ok(Drawn { metric, rows })
    }

    pub(crate) async fn drilled_metrics(
        &self,
        dashboard: &DefinitionId,
        widget: &DefinitionId,
    ) -> Result<DrilledWidget, CustomError> {
        let stored = self.widget_on(dashboard, widget).await?;
        let drawn = metric_id(kinds::widget::drawn_metric(&stored).unwrap_or_default())?;
        let details = kinds::widget::detail_metrics(&stored)
            .iter()
            .map(|named| metric_id(named))
            .collect::<Result<_, _>>()?;
        let metrics = Drilled::of(details).unwrap_or_else(|| Drilled::one(drawn.clone()));

        Ok(DrilledWidget {
            metrics,
            drawn,
            roles: kinds::widget::roles(&stored),
        })
    }

    async fn widget_on(
        &self,
        dashboard: &DefinitionId,
        widget: &DefinitionId,
    ) -> Result<Value, CustomError> {
        let body = self.dashboard_body(dashboard).await?;
        let missing = || not_found(DefinitionKind::Widget, widget);
        if !kinds::dashboard::drawn(&body)
            .iter()
            .any(|named| named == widget.as_str())
        {
            return Err(missing());
        }

        self.definitions
            .get(DefinitionKind::Widget, widget)
            .await
            .map_err(CustomError::Store)?
            .ok_or_else(missing)
    }

    async fn dashboard_body(&self, dashboard: &DefinitionId) -> Result<Value, CustomError> {
        self.seen(dashboard).await?;

        self.definitions
            .get(DefinitionKind::Dashboard, dashboard)
            .await
            .map_err(CustomError::Store)?
            .ok_or_else(|| not_found(DefinitionKind::Dashboard, dashboard))
    }

    async fn metric_bodies(&self, names: &[String]) -> Result<Option<Vec<Value>>, CustomError> {
        if names.is_empty() {
            return Ok(None);
        }

        let mut bodies = Vec::with_capacity(names.len());
        for named in names {
            let Ok(metric) = DefinitionId::parse(named) else {
                return Ok(None);
            };
            let body = self
                .definitions
                .get(DefinitionKind::Metric, &metric)
                .await
                .map_err(CustomError::Store)?;
            let Some(body) = body else {
                return Ok(None);
            };
            bodies.push(body);
        }

        Ok(Some(bodies))
    }

    async fn all_windowed(&self, bodies: &[Value]) -> bool {
        for body in bodies {
            if self.clock_of(DefinitionKind::Metric, body).await.is_none() {
                return false;
            }
        }

        true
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

fn metric_id(named: &str) -> Result<DefinitionId, CustomError> {
    DefinitionId::parse(named).map_err(|_| CustomError::NotFound {
        kind: DefinitionKind::Metric,
        id: named.to_owned(),
    })
}
