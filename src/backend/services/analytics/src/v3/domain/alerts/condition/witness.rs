use serde_json::{Value, json};

use crate::v3::domain::alerts::scalar::Number;

pub(crate) const MAX_WITNESS_ROWS: usize = 5;
pub(crate) const MAX_WITNESS_CELL_CHARS: usize = 256;

const _: () = assert!(
    MAX_WITNESS_ROWS >= 5 && MAX_WITNESS_CELL_CHARS >= 256,
    "a stored witness is read back against these bounds, so they only widen"
);

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Witness {
    pub(crate) matched: u64,
    pub(crate) answered: u64,
    pub(crate) columns: Vec<String>,
    pub(crate) rows: WitnessRows,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WitnessRows(Vec<Vec<Value>>);

impl WitnessRows {
    pub(crate) fn new(width: usize, rows: Vec<Vec<Value>>) -> Option<Self> {
        let fits = rows.len() <= MAX_WITNESS_ROWS && rows.iter().all(|row| row.len() == width);

        fits.then_some(Self(rows))
    }

    pub(super) fn projected<'a>(
        positions: &[usize],
        rows: impl Iterator<Item = &'a Vec<Value>>,
    ) -> Self {
        Self(
            rows.take(MAX_WITNESS_ROWS)
                .map(|row| {
                    positions
                        .iter()
                        .map(|position| row.get(*position).map_or(Value::Null, kept))
                        .collect()
                })
                .collect(),
        )
    }

    pub(crate) fn as_slice(&self) -> &[Vec<Value>] {
        &self.0
    }
}

impl Witness {
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "matched": self.matched,
            "answered": self.answered,
            "columns": self.columns,
            "rows": self.rows.0,
        })
    }

    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        let matched = value.get("matched")?.as_u64()?;
        let answered = value.get("answered")?.as_u64()?;
        let columns = value
            .get("columns")?
            .as_array()?
            .iter()
            .map(|column| column.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        let rows = value
            .get("rows")?
            .as_array()?
            .iter()
            .map(|row| row.as_array().cloned())
            .collect::<Option<Vec<_>>>()?;
        let rows = WitnessRows::new(columns.len(), rows)?;

        Some(Self {
            matched,
            answered,
            columns,
            rows,
        })
    }
}

fn kept(cell: &Value) -> Value {
    match cell {
        Value::Number(_) => Number::parse(cell).map_or_else(|| cell.clone(), Number::to_json),
        Value::String(text) => Value::String(cut(text)),
        Value::Array(_) | Value::Object(_) => Value::String(cut(&cell.to_string())),
        Value::Null | Value::Bool(_) => cell.clone(),
    }
}

fn cut(text: &str) -> String {
    text.chars().take(MAX_WITNESS_CELL_CHARS).collect()
}
