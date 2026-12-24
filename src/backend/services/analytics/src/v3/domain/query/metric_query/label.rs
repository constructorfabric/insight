use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::v3::domain::one_line::one_line;

const MAX_FIELD_LABEL_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct FieldLabel(String);

#[derive(Debug, Error)]
#[error("a field `label` is 1 to {MAX_FIELD_LABEL_CHARS} characters of text on one line")]
pub(crate) struct LabelError;

impl TryFrom<String> for FieldLabel {
    type Error = LabelError;

    fn try_from(given: String) -> Result<Self, Self::Error> {
        one_line(&given, MAX_FIELD_LABEL_CHARS)
            .map(|text| Self(text.to_owned()))
            .ok_or(LabelError)
    }
}

impl FieldLabel {
    pub(super) fn fixed(text: &'static str) -> Self {
        Self(text.to_owned())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<FieldLabel> for String {
    fn from(label: FieldLabel) -> Self {
        label.0
    }
}
