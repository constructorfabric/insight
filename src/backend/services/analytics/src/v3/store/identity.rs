use std::collections::{HashMap, HashSet};

use authenticator_sdk::Bearer;
use uuid::Uuid;

use crate::v3::domain::access::{Caller, PersonId, Role, TenantId};

pub(crate) use insight_identity::IdentityError;

#[cfg(test)]
const FIXED_CALLER: Uuid = Uuid::nil();

#[derive(Debug, Clone)]
pub(crate) struct IdentityClient {
    mode: Mode,
}

#[derive(Debug, Clone)]
enum Mode {
    Live(insight_identity::IdentityClient),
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
    reports: bool,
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
    fn caller(&self, bearer: &Bearer, tenant: TenantId) -> Option<Caller> {
        let fallback = self.caller?;
        let asking = bearer
            .header_value()
            .to_str()
            .ok()
            .and_then(named_in)
            .unwrap_or(fallback);
        let role = if self.members.contains(&asking) {
            Role::Member
        } else {
            self.role
        };

        Some(Caller {
            person: PersonId::new(asking),
            role,
            tenant,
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

#[cfg_attr(
    not(test),
    expect(
        clippy::infallible_destructuring_match,
        reason = "Mode has a second variant, the Fixed test double, under cfg(test)"
    )
)]
impl IdentityClient {
    pub(crate) fn new(base_url: &str) -> anyhow::Result<Self> {
        Ok(Self {
            mode: Mode::Live(insight_identity::IdentityClient::new(base_url)?),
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
                reports: false,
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
            Mode::Live(_) => unreachable!("a fixed answer is fixed"),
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
    pub(crate) fn with_reports(self, reports: bool) -> Self {
        self.with(|fixed| Fixed { reports, ..fixed })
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
            Mode::Live(_) => self,
        }
    }

    pub(crate) fn is_configured(&self) -> bool {
        match &self.mode {
            Mode::Live(client) => client.is_configured(),
            #[cfg(test)]
            Mode::Fixed(_) => true,
        }
    }

    pub(crate) async fn caller(
        &self,
        bearer: &Bearer,
        tenant: TenantId,
    ) -> Result<Option<Caller>, IdentityError> {
        let client = match &self.mode {
            Mode::Live(client) => client,
            #[cfg(test)]
            Mode::Fixed(fixed) => return Ok(fixed.caller(bearer, tenant)),
        };

        let me = client.me(bearer).await?;
        let role = if me.access.is_admin() {
            Role::Administrator
        } else {
            Role::Member
        };

        Ok(Some(Caller {
            person: PersonId::new(me.person_id),
            role,
            tenant,
        }))
    }

    pub(crate) async fn knows(
        &self,
        bearer: &Bearer,
        person: PersonId,
    ) -> Result<bool, IdentityError> {
        let client = match &self.mode {
            Mode::Live(client) => client,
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

        client.knows(bearer, person.uuid()).await
    }

    pub(crate) async fn names(
        &self,
        bearer: &Bearer,
        people: &[PersonId],
    ) -> Result<HashMap<PersonId, String>, IdentityError> {
        let client = match &self.mode {
            Mode::Live(client) => client,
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

        let ids = uuids(people);
        let named = client.people(bearer, &ids).await?;

        Ok(named.into_iter().map(shown).collect())
    }

    pub(crate) async fn visible(
        &self,
        bearer: &Bearer,
        ids: &[PersonId],
    ) -> Result<HashSet<PersonId>, IdentityError> {
        let client = match &self.mode {
            Mode::Live(client) => client,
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

        let visible = client.visible(bearer, &uuids(ids)).await?;

        Ok(visible.into_iter().map(PersonId::new).collect())
    }

    pub(crate) async fn tenant_people(
        &self,
        bearer: &Bearer,
    ) -> Result<Vec<(PersonId, String)>, IdentityError> {
        let client = match &self.mode {
            Mode::Live(client) => client,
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

        let roster = client.tenant_roster(bearer).await?;

        Ok(roster.into_iter().map(shown).collect())
    }

    pub(crate) async fn profile_attribute(
        &self,
        bearer: &Bearer,
        people: &[PersonId],
        field: &str,
        source: Option<&str>,
    ) -> Result<HashMap<PersonId, String>, IdentityError> {
        if people.is_empty() || field.trim().is_empty() {
            return Ok(HashMap::new());
        }
        let client = match &self.mode {
            Mode::Live(client) => client,
            #[cfg(test)]
            Mode::Fixed(_) => return Ok(HashMap::new()),
        };

        let profiles = client.profiles(bearer, &uuids(people), source).await?;

        Ok(attribute_values(profiles, field))
    }

    pub(crate) async fn caller_has_reports(
        &self,
        bearer: &Bearer,
        caller: PersonId,
        people: &[PersonId],
    ) -> Result<bool, IdentityError> {
        let client = match &self.mode {
            Mode::Live(client) => client,
            #[cfg(test)]
            Mode::Fixed(fixed) => return Ok(fixed.reports),
        };
        if people.is_empty() {
            return Ok(false);
        }

        let reports = client.direct_reports(bearer, caller.uuid()).await?;

        Ok(has_report_in(&reports, people))
    }

    pub(crate) async fn holds_admin(
        &self,
        bearer: &Bearer,
        person: PersonId,
    ) -> Result<bool, IdentityError> {
        let client = match &self.mode {
            Mode::Live(client) => client,
            #[cfg(test)]
            Mode::Fixed(fixed) => return fixed.roster.holds(person),
        };

        client.holds_admin(bearer, person.uuid()).await
    }

    pub(crate) async fn admins(&self, bearer: &Bearer) -> Result<Vec<PersonId>, IdentityError> {
        let client = match &self.mode {
            Mode::Live(client) => client,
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

        let admins = client.admins(bearer).await?;

        Ok(admins.into_iter().map(PersonId::new).collect())
    }
}

fn uuids(people: &[PersonId]) -> Vec<Uuid> {
    people.iter().map(|person| person.uuid()).collect()
}

fn shown(person: insight_identity::Person) -> (PersonId, String) {
    let name = [person.display_name, person.username, person.email]
        .into_iter()
        .flatten()
        .find(|name| !name.trim().is_empty())
        .unwrap_or_else(|| person.person_id.to_string());

    (PersonId::new(person.person_id), name)
}

fn attribute_values(
    profiles: Vec<insight_identity::Profile>,
    field: &str,
) -> HashMap<PersonId, String> {
    profiles
        .into_iter()
        .filter_map(|mut profile| {
            let value = profile.attributes.remove(field)?;
            let filled = !value.trim().is_empty();
            filled.then(|| (PersonId::new(profile.person_id), value))
        })
        .collect()
}

fn has_report_in(reports: &[Uuid], people: &[PersonId]) -> bool {
    let roster: HashSet<Uuid> = uuids(people).into_iter().collect();

    reports.iter().any(|report| roster.contains(report))
}

#[cfg(test)]
fn named_in(authorization: &str) -> Option<Uuid> {
    let token = authorization.strip_prefix("Bearer ")?;

    Uuid::parse_str(token.trim()).ok()
}

#[cfg(test)]
mod tests;
