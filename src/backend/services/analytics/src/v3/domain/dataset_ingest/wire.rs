use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

use super::batch::Submitted;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    JsonArray,
    Ndjson,
}

impl Format {
    pub(crate) fn of_content_type(value: &str) -> Option<Self> {
        let essence = value.split(';').next().unwrap_or_default().trim();

        if essence.eq_ignore_ascii_case("application/json") {
            return Some(Self::JsonArray);
        }
        if essence.eq_ignore_ascii_case("application/x-ndjson") {
            return Some(Self::Ndjson);
        }
        None
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sent {
    key: String,
    raw_data: Value,
}

impl From<Sent> for Submitted {
    fn from(sent: Sent) -> Self {
        Self {
            key: sent.key,
            raw_data: sent.raw_data,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum DecodeError {
    #[error("the body is not valid UTF-8")]
    NotText,
    #[error("the body is not a JSON array of {{\"key\", \"raw_data\"}} objects")]
    NotAnArray,
    #[error("line {line} is not a {{\"key\", \"raw_data\"}} object")]
    BadLine { line: usize },
}

pub(crate) fn decode(format: Format, body: &[u8]) -> Result<Vec<Submitted>, DecodeError> {
    match format {
        Format::JsonArray => serde_json::from_slice::<Vec<Sent>>(body)
            .map(|sent| sent.into_iter().map(Submitted::from).collect())
            .map_err(|_| DecodeError::NotAnArray),

        Format::Ndjson => {
            let text = std::str::from_utf8(body).map_err(|_| DecodeError::NotText)?;
            text.lines()
                .enumerate()
                .filter(|(_, line)| !line.trim().is_empty())
                .map(|(index, line)| {
                    serde_json::from_str::<Sent>(line)
                        .map(Submitted::from)
                        .map_err(|_| DecodeError::BadLine { line: index + 1 })
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests;
