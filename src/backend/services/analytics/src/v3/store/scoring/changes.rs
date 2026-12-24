use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use crate::v3::domain::scoring::roles::{MainRoleRule, PersonRole};
use crate::v3::store::scoring_catalog::{Catalog, RoleRecord};

#[derive(Debug, PartialEq)]
pub(super) struct RowChanges<'a, T> {
    pub(super) removed: Vec<Uuid>,
    pub(super) changed: Vec<&'a T>,
    pub(super) added: Vec<&'a T>,
}

#[derive(Debug, PartialEq)]
pub(super) struct RuleChange<'a> {
    pub(super) stored_id: Uuid,
    pub(super) rule: &'a MainRoleRule,
}

#[derive(Debug, PartialEq)]
pub(super) struct CatalogChanges<'a> {
    pub(super) roles: RowChanges<'a, RoleRecord>,
    pub(super) assignments: RowChanges<'a, PersonRole>,
    pub(super) rule: Option<RuleChange<'a>>,
}

pub(super) fn catalog_changes<'a>(before: &Catalog, after: &'a Catalog) -> CatalogChanges<'a> {
    CatalogChanges {
        roles: row_changes(&before.roles, &after.roles, |role| role.id),
        assignments: row_changes(&before.assignments, &after.assignments, |row| row.id),
        rule: (before.rule != after.rule).then_some(RuleChange {
            stored_id: before.rule.id,
            rule: &after.rule,
        }),
    }
}

fn row_changes<'a, T: PartialEq>(
    before: &[T],
    after: &'a [T],
    id: impl Fn(&T) -> Uuid,
) -> RowChanges<'a, T> {
    let stored: HashMap<Uuid, &T> = before.iter().map(|row| (id(row), row)).collect();
    let kept: HashSet<Uuid> = after.iter().map(&id).collect();
    let mut changed = Vec::new();
    let mut added = Vec::new();
    for row in after {
        match stored.get(&id(row)) {
            Some(old) if *old == row => {}
            Some(_) => changed.push(row),
            None => added.push(row),
        }
    }

    RowChanges {
        removed: before
            .iter()
            .map(&id)
            .filter(|stored_id| !kept.contains(stored_id))
            .collect(),
        changed,
        added,
    }
}
