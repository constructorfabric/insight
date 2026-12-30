use serde::Deserialize;
use serde_json::Value;

use super::{Widget, WidgetError, drawn_metric, source_of, stored_metric};
use crate::v3::domain::datasets::Datasets;
use crate::v3::domain::definition::Lookup;
use crate::v3::domain::kinds::KindError;
use crate::v3::domain::query::metric::Metric;
use crate::v3::domain::query::metric_query::ColumnShape;

pub(super) const MOST_DETAILS: usize = 4;

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum Detail {
    One(String),
    Several(Vec<String>),
}

impl Detail {
    pub(super) fn names(&self) -> &[String] {
        match self {
            Self::One(named) => std::slice::from_ref(named),
            Self::Several(named) => named,
        }
    }

    fn into_names(self) -> Vec<String> {
        match self {
            Self::One(named) => vec![named],
            Self::Several(named) => named,
        }
    }
}

#[derive(Debug)]
pub(crate) struct DetailsDiffer {
    pub(crate) first: String,
    pub(crate) other: String,
    pub(crate) column: String,
}

pub(super) async fn check_details(
    widget: &Widget,
    names: &[String],
    definitions: &dyn Lookup,
    datasets: &dyn Datasets,
) -> Result<(), KindError> {
    check_detail_names(names).map_err(KindError::Widget)?;

    let mut shaped = Vec::with_capacity(names.len());
    for named in names {
        let Metric::Query(detail) = stored_metric(named, definitions).await? else {
            return Err(KindError::Widget(WidgetError::CompositeDetail(
                named.clone(),
            )));
        };
        let source = source_of(&detail, datasets).await?;
        let dated = source.clocked(&detail);
        widget
            .check_detail_against(named, &detail, dated)
            .map_err(KindError::Widget)?;

        if let Some(shapes) = source.shapes(&detail, dated) {
            shaped.push((named.as_str(), shapes));
        }
    }

    same_columns(
        shaped
            .iter()
            .map(|(named, shapes)| (*named, shapes.as_slice())),
    )
    .map_err(|differ| KindError::Widget(WidgetError::DetailsDiffer(differ)))
}

fn check_detail_names(names: &[String]) -> Result<(), WidgetError> {
    if !(1..=MOST_DETAILS).contains(&names.len()) {
        return Err(WidgetError::DetailCount(names.len()));
    }

    for (index, named) in names.iter().enumerate() {
        if names[..index].contains(named) {
            return Err(WidgetError::RepeatedDetail(named.clone()));
        }
    }

    Ok(())
}

pub(crate) fn same_columns<'a>(
    details: impl IntoIterator<Item = (&'a str, &'a [ColumnShape])>,
) -> Result<(), DetailsDiffer> {
    let mut details = details.into_iter();
    let Some((first, ours)) = details.next() else {
        return Ok(());
    };

    for (other, theirs) in details {
        if let Some(column) = differing_column(ours, theirs) {
            return Err(DetailsDiffer {
                first: first.to_owned(),
                other: other.to_owned(),
                column: column.to_owned(),
            });
        }
    }

    Ok(())
}

fn differing_column<'a>(ours: &'a [ColumnShape], theirs: &'a [ColumnShape]) -> Option<&'a str> {
    for (index, column) in ours.iter().enumerate() {
        if theirs.get(index) != Some(column) {
            return Some(&column.name);
        }
    }

    theirs.get(ours.len()).map(|column| column.name.as_str())
}

pub(crate) fn detail_metrics(body: &Value) -> Vec<String> {
    body.get("detail")
        .and_then(|detail| Detail::deserialize(detail).ok())
        .map(Detail::into_names)
        .unwrap_or_default()
}

pub(crate) fn drilled_metrics(body: &Value) -> Vec<String> {
    let details = detail_metrics(body);
    if !details.is_empty() {
        return details;
    }

    drawn_metric(body).map(str::to_owned).into_iter().collect()
}
