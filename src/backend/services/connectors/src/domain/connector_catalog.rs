use serde::{Deserialize, Serialize};

const EMBEDDED: &str = include_str!("../../connector-catalog.json");
const MOCK_CONNECTOR: &str = "mock";

#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct ConnectorCatalog {
    pub connectors: Vec<CatalogEntry>,
}

impl toolkit::api::api_dto::ResponseApiDto for ConnectorCatalog {}

#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct CatalogEntry {
    pub name: String,
    pub title: String,
    pub area: String,
    pub readme: Option<String>,
    pub schedule: Vec<String>,
    pub ui_supported: bool,
    pub bundled_connectors: Vec<BundledConnector>,
    pub fields: Vec<CatalogField>,
}

#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct BundledConnector {
    pub name: String,
    pub title: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is an independent JSON key of the catalog"
)]
pub(crate) struct CatalogField {
    pub key: String,
    pub title: Option<String>,
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub field_type: FieldType,
    pub items: Option<ItemType>,
    pub required: bool,
    pub secret: bool,
    pub default: Option<serde_json::Value>,
    pub order: Option<i64>,
    /// For an array, the format of each item.
    pub format: Option<String>,
    /// For an array, the pattern of each item.
    pub pattern: Option<String>,
    pub network: Option<Network>,
    /// True when the field picks the host, port, transport security or account that a saved credential is used for. A change to the field needs every secret field again in the same change.
    pub credential_route: bool,
    /// True when the value can be long. The form shows a box with many lines. For an array, each line is one item.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiline: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maximum: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_length: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_items: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_items: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum FieldType {
    String,
    Integer,
    Boolean,
    Array,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ItemType {
    String,
    Integer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Network {
    Url,
    Host,
}

impl CatalogEntry {
    pub(crate) fn bundled_names(&self) -> Vec<String> {
        self.bundled_connectors
            .iter()
            .map(|bundled| bundled.name.clone())
            .collect()
    }
}

impl ConnectorCatalog {
    pub(crate) fn entry(&self, name: &str) -> Option<&CatalogEntry> {
        self.connectors.iter().find(|entry| entry.name == name)
    }

    pub(crate) fn main_of(&self, bundled: &str) -> Option<&CatalogEntry> {
        self.connectors.iter().find(|entry| {
            entry
                .bundled_connectors
                .iter()
                .any(|connector| connector.name == bundled)
        })
    }

    pub(crate) fn title_of(&self, name: &str) -> Option<&str> {
        self.connectors.iter().find_map(|entry| {
            if entry.name == name {
                return Some(entry.title.as_str());
            }
            entry
                .bundled_connectors
                .iter()
                .find(|bundled| bundled.name == name)
                .map(|bundled| bundled.title.as_str())
        })
    }
}

pub(crate) fn load(show_mock: bool) -> serde_json::Result<ConnectorCatalog> {
    let mut catalog: ConnectorCatalog = serde_json::from_str(EMBEDDED)?;
    if !show_mock {
        catalog
            .connectors
            .retain(|entry| entry.name != MOCK_CONNECTOR);
    }
    Ok(catalog)
}

#[cfg(test)]
mod tests;
