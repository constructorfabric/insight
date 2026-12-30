use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::Value;

use super::{KindError, Reference};
use crate::v3::domain::definition::DefinitionKind;
use crate::v3::domain::query::time_window::{RequestedRange, WindowError};

/// How wide a widget is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum WidgetSize {
    /// A quarter of the row.
    Small,
    /// Half of the row.
    Medium,
    /// The full row.
    Large,
}

/// A stored widget, by name.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub(crate) struct WidgetItem {
    pub(crate) widget: String,
    /// `medium` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) size: Option<WidgetSize>,
}

/// A section title, over the widgets that follow it.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub(crate) struct HeadingItem {
    pub(crate) heading: String,
}

/// A line of prose between widgets — what a number means, what it leaves out.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub(crate) struct TextItem {
    pub(crate) text: String,
}

/// One thing a dashboard draws.
///
/// An item names exactly one of `widget`, `heading` or `text`, so an item
/// naming two things at once is a refusal rather than one of them quietly
/// dropped. The item ignores a field that its kind does not read.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Item {
    Widget(WidgetItem),
    Heading(HeadingItem),
    Text(TextItem),
}

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let item = Value::deserialize(deserializer)?;
        let names = |key: &str| item.get(key).is_some();

        if names("size") && !names("widget") {
            return Err(de::Error::custom(
                "unknown field `size`, expected `size` on a widget item",
            ));
        }

        let parsed = match (names("widget"), names("heading"), names("text")) {
            (true, false, false) => WidgetItem::deserialize(&item).map(Self::Widget),
            (false, true, false) => HeadingItem::deserialize(&item).map(Self::Heading),
            (false, false, true) => TextItem::deserialize(&item).map(Self::Text),
            _ => {
                return Err(de::Error::custom(
                    "an item names exactly one of `widget`, `heading` or `text`",
                ));
            }
        };

        parsed.map_err(de::Error::custom)
    }
}

impl Item {
    pub(crate) fn widget(&self) -> Option<&str> {
        match self {
            Self::Widget(item) => Some(&item.widget),
            Self::Heading(_) | Self::Text(_) => None,
        }
    }
}

fn widgets(body: &Value) -> Vec<String> {
    let mut names = Vec::new();

    if let Some(Value::Array(items)) = body.get("items") {
        names.extend(
            items
                .iter()
                .filter_map(|item| item.get("widget")?.as_str())
                .map(str::to_owned),
        );
    }

    match body.get("widgets") {
        Some(Value::String(one)) => names.push(one.clone()),
        Some(Value::Array(many)) => {
            names.extend(many.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        _ => {}
    }

    names
}

pub(crate) fn drawn(body: &Value) -> Vec<String> {
    let mut drawn: Vec<String> = Vec::new();

    for widget in widgets(body) {
        if !drawn.contains(&widget) {
            drawn.push(widget);
        }
    }

    drawn
}

fn renamed(mut body: Value, from: &str, to: &str) -> Value {
    if let Some(Value::Array(items)) = body.get_mut("items") {
        for item in items {
            let Some(widget) = item.get_mut("widget") else {
                continue;
            };
            if widget.as_str() == Some(from) {
                *widget = Value::String(to.to_owned());
            }
        }
    }

    body
}

pub(crate) fn laid_out(previous: Value, items: &[Item]) -> Result<Value, serde_json::Error> {
    let mut object = match previous {
        Value::Object(fields) => fields,
        _ => serde_json::Map::new(),
    };
    object.remove("widgets");
    object.insert("items".to_owned(), serde_json::to_value(items)?);

    Ok(Value::Object(object))
}

pub(crate) fn check(body: &Value) -> Result<(), KindError> {
    let offered = body
        .get("time_ranges")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let default = body.get("default_range");

    for token in offered.iter().chain(default) {
        let Some(token) = token.as_str() else {
            return Err(KindError::Range(WindowError::Range(token.to_string())));
        };
        RequestedRange::parse(token).map_err(KindError::Range)?;
    }

    items(body).map_err(KindError::Body)?;

    Ok(())
}

fn items(body: &Value) -> Result<Vec<Item>, serde_json::Error> {
    let Some(Value::Array(items)) = body.get("items") else {
        return Ok(Vec::new());
    };

    items
        .iter()
        .enumerate()
        .map(|(place, item)| {
            Item::deserialize(item)
                .map_err(|error| de::Error::custom(format_args!("items[{place}]: {error}")))
        })
        .collect()
}

pub(crate) fn refers_to(body: &Value) -> Vec<Reference> {
    widgets(body)
        .into_iter()
        .map(|widget| Reference::new(DefinitionKind::Widget, widget))
        .collect()
}

pub(crate) fn rename_reference(body: Value, from: &str, to: &str) -> Value {
    let mut body = renamed(body, from, to);

    match body.get_mut("widgets") {
        Some(Value::String(one)) if one == from => to.clone_into(one),
        Some(Value::Array(many)) => {
            for entry in many {
                if entry.as_str() == Some(from) {
                    *entry = Value::String(to.to_owned());
                }
            }
        }
        _ => {}
    }

    body
}

#[cfg(test)]
mod tests;
