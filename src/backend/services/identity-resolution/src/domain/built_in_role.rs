use sea_orm::prelude::DateTime;
use uuid::Uuid;

use crate::infra::db::roles_repo::{ADMIN_ROLE_ID, OWNER_ROLE_ID};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltInRole {
    Admin,
    Owner,
}

impl BuiltInRole {
    pub const ALL: [Self; 2] = [Self::Admin, Self::Owner];

    #[must_use]
    pub const fn id(self) -> Uuid {
        match self {
            Self::Admin => ADMIN_ROLE_ID,
            Self::Owner => OWNER_ROLE_ID,
        }
    }

    #[must_use]
    pub fn parse(role_id: Uuid) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.id() == role_id)
    }
}

/// One assignment of a built-in role that is in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Assignment {
    pub person_role_id: Uuid,
    pub person_id: Uuid,
    pub role: BuiltInRole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    OwnerRequired,
    OwnerNeedsAdmin,
    AlreadyOwner,
    OwnerStartsLater,
    OwnerKeepsAdmin,
    LastAdmin,
    LastOwner,
}

// INVARIANT: a person who holds `owner` also holds `admin`. `check_owner_grant`
// and `check_revoke` keep it, over all assignments in force in the tenant.
pub fn check_owner_grant(
    person: Uuid,
    caller: Uuid,
    valid_from: Option<DateTime>,
    now: DateTime,
    in_force: &[Assignment],
) -> Result<(), Refusal> {
    if !holds(in_force, caller, BuiltInRole::Owner) {
        return Err(Refusal::OwnerRequired);
    }
    if !holds(in_force, person, BuiltInRole::Admin) {
        return Err(Refusal::OwnerNeedsAdmin);
    }
    if holds(in_force, person, BuiltInRole::Owner) {
        return Err(Refusal::AlreadyOwner);
    }
    if valid_from.is_some_and(|from| from > now) {
        return Err(Refusal::OwnerStartsLater);
    }
    Ok(())
}

/// `persons` are all the persons whose accounts the correction takes or gives.
pub fn check_correction(
    persons: &[Uuid],
    caller: Uuid,
    in_force: &[Assignment],
) -> Result<(), Refusal> {
    let of_an_owner = persons
        .iter()
        .any(|person| holds(in_force, *person, BuiltInRole::Owner));
    if of_an_owner && !holds(in_force, caller, BuiltInRole::Owner) {
        return Err(Refusal::OwnerRequired);
    }
    Ok(())
}

pub fn check_revoke(
    revoked: &Assignment,
    caller: Uuid,
    in_force: &[Assignment],
) -> Result<(), Refusal> {
    let is_last = in_force.iter().filter(|a| a.role == revoked.role).count() <= 1;
    match revoked.role {
        BuiltInRole::Admin if is_last => Err(Refusal::LastAdmin),
        BuiltInRole::Admin if holds(in_force, revoked.person_id, BuiltInRole::Owner) => {
            Err(Refusal::OwnerKeepsAdmin)
        }
        BuiltInRole::Owner if !holds(in_force, caller, BuiltInRole::Owner) => {
            Err(Refusal::OwnerRequired)
        }
        BuiltInRole::Owner if is_last => Err(Refusal::LastOwner),
        BuiltInRole::Admin | BuiltInRole::Owner => Ok(()),
    }
}

fn holds(in_force: &[Assignment], person: Uuid, role: BuiltInRole) -> bool {
    in_force
        .iter()
        .any(|a| a.person_id == person && a.role == role)
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;
    use crate::domain::resolution::EXCLUDED_PERSON;

    const ADMIN: Uuid = Uuid::from_u128(1);
    const OWNER: Uuid = Uuid::from_u128(2);
    const SECOND_OWNER: Uuid = Uuid::from_u128(3);
    const MEMBER: Uuid = Uuid::from_u128(4);

    fn assigned(person_id: Uuid, role: BuiltInRole) -> Assignment {
        Assignment {
            person_role_id: Uuid::now_v7(),
            person_id,
            role,
        }
    }

    fn owners(people: &[Uuid]) -> Vec<Assignment> {
        people
            .iter()
            .flat_map(|person| BuiltInRole::ALL.map(|role| assigned(*person, role)))
            .collect()
    }

    #[test]
    fn only_the_ids_of_built_in_roles_parse() {
        for role in BuiltInRole::ALL {
            assert_eq!(BuiltInRole::parse(role.id()), Some(role));
        }
        assert_eq!(BuiltInRole::parse(Uuid::from_u128(9)), None);
    }

    fn now() -> DateTime {
        chrono::DateTime::UNIX_EPOCH.naive_utc() + TimeDelta::days(20_000)
    }

    #[test]
    fn only_an_owner_grants_owner_and_only_now_to_an_admin_who_is_not_an_owner() {
        let mut in_force = owners(&[OWNER, SECOND_OWNER]);
        in_force.push(assigned(ADMIN, BuiltInRole::Admin));
        let later = now() + TimeDelta::microseconds(1);
        let earlier = now() - TimeDelta::days(1);

        for (case, person, caller, valid_from, expected) in [
            ("an owner to an admin", ADMIN, OWNER, None, Ok(())),
            ("a start in the past", ADMIN, OWNER, Some(earlier), Ok(())),
            ("a start now", ADMIN, OWNER, Some(now()), Ok(())),
            (
                "a start in the future",
                ADMIN,
                OWNER,
                Some(later),
                Err(Refusal::OwnerStartsLater),
            ),
            (
                "an owner to a member",
                MEMBER,
                OWNER,
                None,
                Err(Refusal::OwnerNeedsAdmin),
            ),
            (
                "an owner to a second owner",
                SECOND_OWNER,
                OWNER,
                None,
                Err(Refusal::AlreadyOwner),
            ),
            (
                "an admin to themselves",
                ADMIN,
                ADMIN,
                None,
                Err(Refusal::OwnerRequired),
            ),
            (
                "an admin to an owner, in the future",
                OWNER,
                ADMIN,
                Some(later),
                Err(Refusal::OwnerRequired),
            ),
        ] {
            assert_eq!(
                check_owner_grant(person, caller, valid_from, now(), &in_force),
                expected,
                "{case}"
            );
        }
    }

    #[test]
    fn only_an_owner_corrects_the_accounts_of_an_owner() {
        let mut in_force = owners(&[OWNER, SECOND_OWNER]);
        in_force.push(assigned(ADMIN, BuiltInRole::Admin));

        for (case, persons, admin_may) in [
            ("bind an account to an owner", vec![OWNER], false),
            (
                "bind the account of a member to an owner",
                vec![OWNER, MEMBER],
                false,
            ),
            (
                "bind the account of an owner to a member",
                vec![MEMBER, OWNER],
                false,
            ),
            ("merge a member into an owner", vec![MEMBER, OWNER], false),
            ("merge an owner into the caller", vec![OWNER, ADMIN], false),
            (
                "detach or exclude the account of an owner",
                vec![EXCLUDED_PERSON, OWNER],
                false,
            ),
            (
                "one owner among many persons",
                vec![MEMBER, ADMIN, SECOND_OWNER],
                false,
            ),
            (
                "persons who are not owners",
                vec![MEMBER, ADMIN, EXCLUDED_PERSON],
                true,
            ),
            ("no person", vec![], true),
        ] {
            let of_admin = check_correction(&persons, ADMIN, &in_force);
            let of_owner = check_correction(&persons, OWNER, &in_force);

            let expected = if admin_may {
                Ok(())
            } else {
                Err(Refusal::OwnerRequired)
            };
            assert_eq!(of_admin, expected, "an admin: {case}");
            assert_eq!(of_owner, Ok(()), "an owner: {case}");
        }
    }

    #[test]
    fn a_revoke_keeps_an_owner_an_admin_and_the_tenant_an_owner_and_an_admin() {
        let admin_and = |people: &[Uuid]| {
            let mut in_force = owners(people);
            in_force.push(assigned(ADMIN, BuiltInRole::Admin));
            in_force
        };
        for (case, in_force, role, person, caller, expected) in [
            (
                "an owner loses admin",
                admin_and(&[OWNER]),
                BuiltInRole::Admin,
                OWNER,
                OWNER,
                Err(Refusal::OwnerKeepsAdmin),
            ),
            (
                "an admin loses admin",
                admin_and(&[OWNER]),
                BuiltInRole::Admin,
                ADMIN,
                ADMIN,
                Ok(()),
            ),
            (
                "the last admin, who is an owner, loses admin",
                owners(&[OWNER]),
                BuiltInRole::Admin,
                OWNER,
                OWNER,
                Err(Refusal::LastAdmin),
            ),
            (
                "an admin revokes one of two owners",
                admin_and(&[OWNER, SECOND_OWNER]),
                BuiltInRole::Owner,
                OWNER,
                ADMIN,
                Err(Refusal::OwnerRequired),
            ),
            (
                "an owner revokes one of two owners",
                admin_and(&[OWNER, SECOND_OWNER]),
                BuiltInRole::Owner,
                SECOND_OWNER,
                OWNER,
                Ok(()),
            ),
            (
                "the last owner revokes their own role",
                admin_and(&[OWNER]),
                BuiltInRole::Owner,
                OWNER,
                OWNER,
                Err(Refusal::LastOwner),
            ),
        ] {
            assert_eq!(
                check_revoke(&assigned(person, role), caller, &in_force),
                expected,
                "{case}"
            );
        }
    }
}
