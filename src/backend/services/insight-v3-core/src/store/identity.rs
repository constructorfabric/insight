use std::collections::{HashMap, HashSet};
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::access::{Caller, PersonId, Role};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

const ADMIN_ROLE_ID: Uuid = Uuid::from_u128(0xa4d1_1000_0000_4000_8000_0000_0000_0001);

const ASSIGNMENTS_PAGE: usize = 500;

const VISIBLE_PERSONS_BATCH: usize = 1000;

const MAX_ROSTER: usize = 2000;

#[cfg(test)]
const FIXED_CALLER: Uuid = Uuid::nil();

#[derive(Debug, Deserialize)]
struct MeResponse {
    person_id: Uuid,
    roles: Vec<MeRole>,
}

#[derive(Debug, Deserialize)]
struct MeRole {
    role_id: Uuid,
}

#[derive(Debug, Deserialize)]
struct NamedPeople {
    items: Vec<NamedPerson>,
}

#[derive(Debug, Deserialize)]
struct PeoplePage {
    items: Vec<NamedPerson>,
    #[serde(default)]
    next_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NamedPerson {
    person_id: Uuid,
    display_name: Option<String>,
    #[serde(default)]
    username: Option<String>,
    email: Option<String>,
}

impl NamedPerson {
    fn shown(self) -> (PersonId, String) {
        let name = [self.display_name, self.username, self.email]
            .into_iter()
            .flatten()
            .find(|name| !name.trim().is_empty())
            .unwrap_or_else(|| self.person_id.to_string());

        (PersonId::new(self.person_id), name)
    }
}

#[derive(Debug, Deserialize)]
struct PersonList {
    items: Vec<PersonSummary>,
}

#[derive(Debug, Deserialize)]
struct PersonSummary {
    person_id: Uuid,
}

#[derive(Debug, Serialize)]
struct VisibleRequest<'a> {
    person_ids: &'a [Uuid],
}

#[derive(Debug, Deserialize)]
struct VisibleResponse {
    visible: Vec<Uuid>,
}

#[derive(Debug, Deserialize)]
struct AssignmentList {
    items: Vec<Assignment>,
}

#[derive(Debug, Deserialize)]
struct Assignment {
    person_id: Uuid,
}

#[derive(Debug, Clone)]
pub(crate) struct IdentityClient {
    mode: Mode,
}

#[derive(Debug, Clone)]
enum Mode {
    Live {
        http: reqwest::Client,
        base_url: String,
    },
    #[cfg(test)]
    Fixed(Fixed),
}

#[cfg(test)]
#[derive(Debug, Clone)]
struct Fixed {
    caller: Option<Uuid>,
    role: Role,
    members: Vec<Uuid>,
    strangers: Vec<Uuid>,
    refused: Vec<Uuid>,
    names: Vec<(Uuid, String)>,
    names_unreachable: bool,
    roster: Roster,
}

#[cfg(test)]
#[derive(Debug, Clone)]
enum Roster {
    Whole(Vec<Uuid>),
    CutShort(Vec<Uuid>),
    Unreachable,
}

#[cfg(test)]
impl Fixed {
    fn caller(&self, authorization: Option<&str>) -> Option<Caller> {
        let fallback = self.caller?;
        let asking = authorization.and_then(named_in).unwrap_or(fallback);
        let role = if self.members.contains(&asking) {
            Role::Member
        } else {
            self.role
        };

        Some(Caller {
            person: PersonId::new(asking),
            role,
        })
    }
}

#[cfg(test)]
impl Roster {
    fn holds(&self, person: PersonId) -> Result<bool, IdentityError> {
        match self {
            Self::Whole(people) | Self::CutShort(people) => Ok(people.contains(&person.uuid())),
            Self::Unreachable => Err(IdentityError::Refused(503)),
        }
    }
}

impl IdentityClient {
    pub(crate) fn new(base_url: &str) -> anyhow::Result<Self> {
        Ok(Self {
            mode: Mode::Live {
                http: insight_http_client::client_builder()?
                    .timeout(REQUEST_TIMEOUT)
                    .build()?,
                base_url: base_url.trim_end_matches('/').to_owned(),
            },
        })
    }

    #[cfg(test)]
    pub(crate) fn fixed(is_admin: bool) -> Self {
        let role = if is_admin {
            Role::Administrator
        } else {
            Role::Member
        };

        Self::fixed_as(FIXED_CALLER, role)
    }

    #[cfg(test)]
    pub(crate) fn admin(caller: Uuid) -> Self {
        Self::fixed_as(caller, Role::Administrator)
    }

    #[cfg(test)]
    fn fixed_as(caller: Uuid, role: Role) -> Self {
        Self {
            mode: Mode::Fixed(Fixed {
                caller: Some(caller),
                role,
                members: Vec::new(),
                strangers: Vec::new(),
                refused: Vec::new(),
                names: Vec::new(),
                names_unreachable: false,
                roster: Roster::Whole(vec![caller]),
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn unidentified() -> Self {
        match Self::fixed(true).mode {
            Mode::Fixed(fixed) => Self {
                mode: Mode::Fixed(Fixed {
                    caller: None,
                    ..fixed
                }),
            },
            Mode::Live { .. } => unreachable!("a fixed answer is fixed"),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_members(self, people: &[Uuid]) -> Self {
        self.with(|fixed| Fixed {
            members: people.to_vec(),
            ..fixed
        })
    }

    #[cfg(test)]
    pub(crate) fn with_names_unreachable(self) -> Self {
        self.with(|fixed| Fixed {
            names_unreachable: true,
            ..fixed
        })
    }

    #[cfg(test)]
    pub(crate) fn with_names(self, names: &[(Uuid, &str)]) -> Self {
        self.with(|fixed| Fixed {
            names: names
                .iter()
                .map(|(person, name)| (*person, (*name).to_owned()))
                .collect(),
            ..fixed
        })
    }

    #[cfg(test)]
    pub(crate) fn with_strangers(self, people: &[Uuid]) -> Self {
        self.with(|fixed| Fixed {
            strangers: people.to_vec(),
            ..fixed
        })
    }

    #[cfg(test)]
    pub(crate) fn refusing(self, people: &[Uuid]) -> Self {
        self.with(|fixed| Fixed {
            refused: people.to_vec(),
            ..fixed
        })
    }

    #[cfg(test)]
    pub(crate) fn with_administrators(self, people: &[Uuid]) -> Self {
        self.with_roster(Roster::Whole(people.to_vec()))
    }

    #[cfg(test)]
    pub(crate) fn with_administrators_cut_short(self, people: &[Uuid]) -> Self {
        self.with_roster(Roster::CutShort(people.to_vec()))
    }

    #[cfg(test)]
    pub(crate) fn with_administrators_unreachable(self) -> Self {
        self.with_roster(Roster::Unreachable)
    }

    #[cfg(test)]
    fn with_roster(self, roster: Roster) -> Self {
        self.with(|fixed| Fixed { roster, ..fixed })
    }

    #[cfg(test)]
    fn with(self, change: impl FnOnce(Fixed) -> Fixed) -> Self {
        match self.mode {
            Mode::Fixed(fixed) => Self {
                mode: Mode::Fixed(change(fixed)),
            },
            Mode::Live { .. } => self,
        }
    }

    pub(crate) fn is_configured(&self) -> bool {
        match &self.mode {
            Mode::Live { base_url, .. } => !base_url.is_empty(),
            #[cfg(test)]
            Mode::Fixed(_) => true,
        }
    }

    pub(crate) async fn caller(
        &self,
        authorization: Option<&str>,
    ) -> Result<Option<Caller>, IdentityError> {
        let (http, base_url) = match &self.mode {
            Mode::Live { http, base_url } => (http, base_url),
            #[cfg(test)]
            Mode::Fixed(fixed) => return Ok(fixed.caller(authorization)),
        };

        let me: MeResponse = read(http, &format!("{base_url}/v1/me"), authorization).await?;
        let role = if me.roles.iter().any(|role| role.role_id == ADMIN_ROLE_ID) {
            Role::Administrator
        } else {
            Role::Member
        };

        Ok(Some(Caller {
            person: PersonId::new(me.person_id),
            role,
        }))
    }

    pub(crate) async fn knows(
        &self,
        authorization: Option<&str>,
        person: PersonId,
    ) -> Result<bool, IdentityError> {
        let (http, base_url) = match &self.mode {
            Mode::Live { http, base_url } => (http, base_url),
            #[cfg(test)]
            Mode::Fixed(fixed) => {
                return match fixed.roster {
                    Roster::Unreachable => Err(IdentityError::Refused(503)),
                    Roster::Whole(_) | Roster::CutShort(_) => {
                        Ok(!fixed.strangers.contains(&person.uuid()))
                    }
                };
            }
        };

        let url = format!("{base_url}/v1/persons?q={person}&limit=1");
        let listed: PersonList = read(http, &url, authorization).await?;

        Ok(listed
            .items
            .iter()
            .any(|found| found.person_id == person.uuid()))
    }

    pub(crate) async fn names(
        &self,
        authorization: Option<&str>,
        people: &[PersonId],
    ) -> Result<HashMap<PersonId, String>, IdentityError> {
        let (http, base_url) = match &self.mode {
            Mode::Live { http, base_url } => (http, base_url),
            #[cfg(test)]
            Mode::Fixed(fixed) => {
                if fixed.names_unreachable {
                    return Err(IdentityError::Refused(503));
                }
                return Ok(fixed
                    .names
                    .iter()
                    .map(|(person, name)| (PersonId::new(*person), name.clone()))
                    .filter(|(person, _)| people.contains(person))
                    .collect());
            }
        };

        let ids: Vec<String> = people.iter().map(ToString::to_string).collect();
        let url = format!(
            "{base_url}/v1/people?visibility=tenant&limit={}&ids={}",
            people.len(),
            ids.join(",")
        );
        let named: NamedPeople = read(http, &url, authorization).await?;

        Ok(named.items.into_iter().map(NamedPerson::shown).collect())
    }

    pub(crate) async fn visible(
        &self,
        authorization: &HeaderValue,
        ids: &[PersonId],
    ) -> Result<HashSet<PersonId>, IdentityError> {
        let (http, base_url) = match &self.mode {
            Mode::Live { http, base_url } => (http, base_url),
            #[cfg(test)]
            Mode::Fixed(fixed) => {
                if ids
                    .iter()
                    .any(|person| fixed.refused.contains(&person.uuid()))
                {
                    return Err(IdentityError::Refused(400));
                }
                return Ok(ids
                    .iter()
                    .copied()
                    .filter(|person| !fixed.strangers.contains(&person.uuid()))
                    .collect());
            }
        };

        let url = format!("{base_url}/v1/visible-persons");
        let asked: Vec<Uuid> = ids.iter().map(|person| person.uuid()).collect();
        let mut visible = HashSet::new();

        for batch in asked.chunks(VISIBLE_PERSONS_BATCH) {
            let response = http
                .post(&url)
                .header(AUTHORIZATION, authorization)
                .json(&VisibleRequest { person_ids: batch })
                .send()
                .await?;
            if !response.status().is_success() {
                return Err(IdentityError::Refused(response.status().as_u16()));
            }

            let answered: VisibleResponse = response.json().await?;
            visible.extend(answered.visible.into_iter().map(PersonId::new));
        }

        Ok(visible)
    }

    pub(crate) async fn tenant_people(
        &self,
        authorization: Option<&str>,
    ) -> Result<Vec<(PersonId, String)>, IdentityError> {
        let (http, base_url) = match &self.mode {
            Mode::Live { http, base_url } => (http, base_url.as_str()),
            #[cfg(test)]
            Mode::Fixed(fixed) => {
                if !fixed.names.is_empty() {
                    return Ok(fixed
                        .names
                        .iter()
                        .map(|(person, name)| (PersonId::new(*person), name.clone()))
                        .collect());
                }
                return match &fixed.roster {
                    Roster::Whole(people) | Roster::CutShort(people) => Ok(people
                        .iter()
                        .copied()
                        .map(|person| (PersonId::new(person), person.to_string()))
                        .collect()),
                    Roster::Unreachable => Err(IdentityError::Refused(503)),
                };
            }
        };

        let mut people = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        loop {
            let mut url = format!("{base_url}/v1/people?visibility=tenant&limit=500");
            if let Some(cursor) = &cursor {
                url.push_str("&cursor=");
                url.push_str(&encode_query(cursor));
            }
            let page: PeoplePage = read(http, &url, authorization).await?;
            for person in page.items {
                let (id, name) = person.shown();
                if people.len() == MAX_ROSTER {
                    return Err(IdentityError::Truncated);
                }
                people.push((id, name));
            }
            let Some(next) = page.next_cursor.filter(|value| !value.is_empty()) else {
                return Ok(people);
            };
            if !seen.insert(next.clone()) {
                return Err(IdentityError::Truncated);
            }
            cursor = Some(next);
        }
    }

    pub(crate) async fn holds_admin(
        &self,
        authorization: Option<&str>,
        person: PersonId,
    ) -> Result<bool, IdentityError> {
        let (http, base_url) = match &self.mode {
            Mode::Live { http, base_url } => (http, base_url),
            #[cfg(test)]
            Mode::Fixed(fixed) => return fixed.roster.holds(person),
        };

        let url =
            format!("{base_url}/v1/person-roles?role={ADMIN_ROLE_ID}&person={person}&active=true");
        let listed: AssignmentList = read(http, &url, authorization).await?;

        Ok(listed
            .items
            .iter()
            .any(|assignment| assignment.person_id == person.uuid()))
    }

    pub(crate) async fn admins(
        &self,
        authorization: Option<&str>,
    ) -> Result<Vec<PersonId>, IdentityError> {
        let (http, base_url) = match &self.mode {
            Mode::Live { http, base_url } => (http, base_url),
            #[cfg(test)]
            Mode::Fixed(fixed) => {
                return match &fixed.roster {
                    Roster::Whole(people) => {
                        Ok(people.iter().copied().map(PersonId::new).collect())
                    }
                    Roster::CutShort(_) => Err(IdentityError::Truncated),
                    Roster::Unreachable => Err(IdentityError::Refused(503)),
                };
            }
        };

        let url = format!(
            "{base_url}/v1/person-roles?role={ADMIN_ROLE_ID}&active=true&limit={ASSIGNMENTS_PAGE}"
        );
        let listed: AssignmentList = read(http, &url, authorization).await?;

        administrators_in(&listed)
    }
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(byte));
            }
            _ => {
                let _ = std::write!(&mut encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

fn administrators_in(listed: &AssignmentList) -> Result<Vec<PersonId>, IdentityError> {
    if listed.items.len() >= ASSIGNMENTS_PAGE {
        return Err(IdentityError::Truncated);
    }

    let mut people: Vec<PersonId> = listed
        .items
        .iter()
        .map(|assignment| PersonId::new(assignment.person_id))
        .collect();
    people.sort_unstable();
    people.dedup();

    Ok(people)
}

async fn read<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    url: &str,
    authorization: Option<&str>,
) -> Result<T, IdentityError> {
    let request = match authorization {
        Some(value) => http.get(url).header(reqwest::header::AUTHORIZATION, value),
        None => http.get(url),
    };

    let response = request.send().await?;
    if !response.status().is_success() {
        return Err(IdentityError::Refused(response.status().as_u16()));
    }

    Ok(response.json().await?)
}

#[cfg(test)]
fn named_in(authorization: &str) -> Option<Uuid> {
    let token = authorization.strip_prefix("Bearer ")?;

    Uuid::parse_str(token.trim()).ok()
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum IdentityError {
    #[error("the identity service could not be reached")]
    Transport(#[from] reqwest::Error),
    #[error("the identity service answered {0}")]
    Refused(u16),
    #[error("the identity service listed a full page of administrators, which may be cut short")]
    Truncated,
}

impl IdentityError {
    pub(crate) fn is_about_the_caller(&self) -> bool {
        matches!(self, Self::Refused(401 | 403))
    }
}

#[cfg(test)]
mod tests;
