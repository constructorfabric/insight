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
    OwnerKeepsAdmin,
    LastAdmin,
    LastOwner,
}

// INVARIANT: a person who holds `owner` also holds `admin`. `check_owner_grant`
// and `check_revoke` keep it, over all assignments in force in the tenant.
pub fn check_owner_grant(
    person: Uuid,
    caller: Uuid,
    in_force: &[Assignment],
) -> Result<(), Refusal> {
    if !holds(in_force, caller, BuiltInRole::Owner) {
        return Err(Refusal::OwnerRequired);
    }
    if !holds(in_force, person, BuiltInRole::Admin) {
        return Err(Refusal::OwnerNeedsAdmin);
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
    use super::*;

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

    #[test]
    fn only_an_owner_grants_owner_and_only_to_an_admin() {
        let mut in_force = owners(&[OWNER]);
        in_force.push(assigned(ADMIN, BuiltInRole::Admin));

        for (case, person, caller, expected) in [
            ("an owner to an admin", ADMIN, OWNER, Ok(())),
            (
                "an owner to a member",
                MEMBER,
                OWNER,
                Err(Refusal::OwnerNeedsAdmin),
            ),
            (
                "an admin to themselves",
                ADMIN,
                ADMIN,
                Err(Refusal::OwnerRequired),
            ),
            (
                "an admin to a member",
                MEMBER,
                ADMIN,
                Err(Refusal::OwnerRequired),
            ),
        ] {
            assert_eq!(
                check_owner_grant(person, caller, &in_force),
                expected,
                "{case}"
            );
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
                "the last owner steps down",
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
