use std::collections::BTreeMap;

use serde::Deserialize;
use uuid::Uuid;

use crate::wire::MeRole;
use crate::{ADMIN_ROLE_ID, OWNER_ROLE_ID};

/// The caller as `/v1/me` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Me {
    pub person_id: Uuid,
    pub access: Access,
}

/// What the built-in roles of a caller give. An owner is also an admin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Member,
    Admin,
    Owner,
}

impl Access {
    pub(crate) fn of(roles: &[MeRole]) -> Self {
        let holds = |role_id| roles.iter().any(|role| role.role_id == role_id);

        match (holds(ADMIN_ROLE_ID), holds(OWNER_ROLE_ID)) {
            (true, true) => Self::Owner,
            (true, false) => Self::Admin,
            (false, _) => Self::Member,
        }
    }

    #[must_use]
    pub const fn is_admin(self) -> bool {
        match self {
            Self::Admin | Self::Owner => true,
            Self::Member => false,
        }
    }

    #[must_use]
    pub const fn is_owner(self) -> bool {
        match self {
            Self::Owner => true,
            Self::Admin | Self::Member => false,
        }
    }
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
