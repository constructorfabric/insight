use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use utoipa::openapi::schema::SchemaType;
use utoipa::openapi::{Object, ObjectBuilder, Type};

use super::model::ManagedBy;
use crate::domain::connector_schedules::{SLUG_MAX_CHARS, SLUG_PATTERN};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum InstanceState {
    Pending,
    Configured,
    Failing,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct SecretFieldState {
    /// Whether the Secret holds a value for the field. The value itself is never served.
    pub(crate) set: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ConnectorInstance {
    pub(crate) connector: String,
    pub(crate) source_id: String,
    pub(crate) display_name: String,
    pub(crate) managed_by: ManagedBy,
    /// True for an instance that only an operator can change.
    pub(crate) read_only: bool,
    /// The Secret `resourceVersion`, also sent as the `ETag`. Absent for an operator instance.
    pub(crate) revision: Option<String>,
    /// The plain catalog fields with their values.
    pub(crate) fields: BTreeMap<String, Value>,
    pub(crate) secret_fields: BTreeMap<String, SecretFieldState>,
    /// The bundled connectors that come with this instance.
    pub(crate) bundled: Vec<String>,
    pub(crate) state: InstanceState,
    /// Why the instance is failing. Never holds a secret value.
    pub(crate) reason: Option<String>,
    pub(crate) created_by: Option<String>,
    pub(crate) created_at: Option<String>,
    pub(crate) updated_by: Option<String>,
    pub(crate) updated_at: Option<String>,
}
impl toolkit::api::api_dto::ResponseApiDto for ConnectorInstance {}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct InstanceList {
    pub(crate) instances: Vec<ConnectorInstance>,
}
impl toolkit::api::api_dto::ResponseApiDto for InstanceList {}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateRequest {
    pub(crate) connector: String,
    #[serde(default)]
    #[schema(schema_with = requested_source_id_schema)]
    pub(crate) source_id: Option<String>,
    pub(crate) display_name: String,
    #[serde(default)]
    pub(crate) fields: Map<String, Value>,
}
impl toolkit::api::api_dto::RequestApiDto for CreateRequest {}

/// A JSON merge patch: an absent key keeps its value, a value replaces it, and `null` clears an optional field.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PatchRequest {
    #[serde(default, deserialize_with = "null_is_a_blank_name")]
    #[schema(value_type = String, required = false)]
    pub(crate) display_name: Option<String>,
    #[serde(default)]
    pub(crate) fields: Map<String, Value>,
}
impl toolkit::api::api_dto::RequestApiDto for PatchRequest {}

pub(crate) fn source_id_schema() -> Object {
    ObjectBuilder::new()
        .schema_type(Type::String)
        .max_length(Some(SLUG_MAX_CHARS))
        .pattern(Some(SLUG_PATTERN))
        .build()
}

fn requested_source_id_schema() -> Object {
    let mut schema = source_id_schema();
    schema.schema_type = SchemaType::from_iter([Type::String, Type::Null]);
    schema.description = Some("Omit it to get `<connector>-<slug of display_name>`.".to_owned());
    schema
}

fn null_is_a_blank_name<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer).map(|name| Some(name.unwrap_or_default()))
}
