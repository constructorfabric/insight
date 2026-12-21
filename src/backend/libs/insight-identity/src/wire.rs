use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::IdentityError;
use crate::model::{Person, Profile};

#[derive(Debug, Deserialize)]
pub(crate) struct MeResponse {
    pub(crate) person_id: Uuid,
    pub(crate) roles: Vec<MeRole>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RolesResponse {
    pub(crate) roles: Vec<MeRole>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MeRole {
    pub(crate) role_id: Uuid,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PeoplePage {
    pub(crate) items: Vec<Person>,
    #[serde(default)]
    pub(crate) next_cursor: Option<String>,
}

impl PeoplePage {
    pub(crate) fn next(&mut self) -> Option<String> {
        self.next_cursor.take().filter(|cursor| !cursor.is_empty())
    }
}

#[derive(Debug, Default)]
pub(crate) struct Cursors {
    seen: HashSet<String>,
}

impl Cursors {
    // INVARIANT: a repeated cursor, or an empty page that names a next one,
    // pages forever; every paged read ends there as cut short.
    pub(crate) fn next(&mut self, page: &mut PeoplePage) -> Result<Option<String>, IdentityError> {
        let Some(next) = page.next() else {
            return Ok(None);
        };
        if page.items.is_empty() || !self.seen.insert(next.clone()) {
            return Err(IdentityError::Truncated);
        }

        Ok(Some(next))
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct PersonList {
    pub(crate) items: Vec<PersonSummary>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PersonSummary {
    pub(crate) person_id: Uuid,
}

#[derive(Debug, Serialize)]
pub(crate) struct PersonIds<'a> {
    pub(crate) person_ids: &'a [Uuid],
}

#[derive(Debug, Deserialize)]
pub(crate) struct VisibleResponse {
    pub(crate) visible: Vec<Uuid>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ProfilesRequest<'a> {
    pub(crate) person_ids: &'a [Uuid],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ProfilesResponse {
    pub(crate) profiles: Vec<Profile>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Subchart {
    pub(crate) root: SubchartRoot,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SubchartRoot {
    #[serde(default)]
    pub(crate) subordinates: Vec<PersonSummary>,
}
