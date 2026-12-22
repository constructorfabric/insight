use std::collections::BTreeMap;

use serde::Deserialize;
use uuid::Uuid;

/// The caller as `/v1/me` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Me {
    pub person_id: Uuid,
    pub is_admin: bool,
}

/// One person of the tenant roster.
#[derive(Debug, Clone, Deserialize)]
pub struct Person {
    pub person_id: Uuid,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
}

/// One profile of `/v1/profiles/batch`.
#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    pub person_id: Uuid,
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
    #[serde(default)]
    pub supervisor: Option<ProfileRelationship>,
}

/// A person a profile links to, such as the supervisor.
#[derive(Debug, Clone, Deserialize)]
pub struct ProfileRelationship {
    pub person_id: Uuid,
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
}
