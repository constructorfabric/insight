use serde::Serialize;

use crate::v3::api::metric_drilldown::{ColumnOut, RowOut, column_out, rows_out};
use crate::v3::domain::drilldown::{Column, Page};
use crate::v3::domain::personal::PersonalSettings;

#[derive(Debug, Serialize)]
pub(super) struct RecordsResponse {
    columns: Vec<ColumnOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<String>,
    rows: Vec<RowOut>,
    next_cursor: Option<String>,
}

pub(super) fn records_out(page: Page, settings: &PersonalSettings) -> RecordsResponse {
    let value_field = settings.value_field.as_str();
    let value = (settings.listed_columns().is_none()
        && page.columns.iter().any(|column| column.key == value_field))
    .then(|| value_field.to_owned());

    RecordsResponse {
        columns: page.columns.iter().map(titled).collect(),
        value,
        rows: rows_out(page.rows),
        next_cursor: page.next_cursor,
    }
}

fn titled(column: &Column) -> ColumnOut {
    let mut out = column_out(column, false);
    if column.label.is_none() {
        out.label = title(&column.key);
    }

    out
}

pub(super) fn title(key: &str) -> String {
    let spaced = key.replace('_', " ").to_lowercase();
    let mut letters = spaced.chars();

    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}
