use serde_json::Value;

use super::WidgetError;
use crate::v3::domain::one_line::one_line;

pub(super) const MAX_DESCRIPTION_CHARS: usize = 160;

#[derive(Debug)]
pub(super) struct WidgetDescription(String);

impl WidgetDescription {
    pub(super) fn of(body: &Value) -> Result<Option<Self>, WidgetError> {
        let Some(given) = body.get("description").filter(|given| !given.is_null()) else {
            return Ok(None);
        };

        given
            .as_str()
            .and_then(|text| one_line(text, MAX_DESCRIPTION_CHARS))
            .map(|text| Some(Self(text.to_owned())))
            .ok_or(WidgetError::Description)
    }
}

pub(super) fn trimmed(mut body: Value) -> Value {
    if let Ok(Some(WidgetDescription(text))) = WidgetDescription::of(&body)
        && let Some(given) = body.get_mut("description")
    {
        *given = Value::String(text);
    }

    body
}
