use chrono::NaiveDate;
use uuid::Uuid;

use crate::v3::domain::scoring::roles::{
    MainRoleRule, PersonRole, ResolvedMain, RoleKind, RoleSource, after_role_deleted,
    apply_main_resolution, apply_run_resolutions,
};
use crate::v3::domain::scoring::{
    Formula, IC_FORMULA_ID, IC_ROLE_ID, MANAGER_FORMULA_ID, MANAGER_ROLE_ID, SEED_RULE_ID,
    default_formula, manager_formula,
};
use crate::v3::store::scoring::StoreError;

const MAX_NAME: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoleRecord {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) formula_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FormulaLink {
    Unchanged,
    Set(Option<Uuid>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Catalog {
    pub(crate) roles: Vec<RoleRecord>,
    pub(crate) assignments: Vec<PersonRole>,
    pub(crate) rule: MainRoleRule,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            roles: builtin_roles(),
            assignments: Vec::new(),
            rule: MainRoleRule {
                id: SEED_RULE_ID,
                source: None,
                field: None,
                cases: Vec::new(),
                default_role_id: Some(IC_ROLE_ID),
            },
        }
    }
}

pub(crate) fn builtin_roles() -> Vec<RoleRecord> {
    vec![
        RoleRecord {
            id: IC_ROLE_ID,
            name: "IC".to_owned(),
            formula_id: Some(IC_FORMULA_ID),
        },
        RoleRecord {
            id: MANAGER_ROLE_ID,
            name: "Manager".to_owned(),
            formula_id: Some(MANAGER_FORMULA_ID),
        },
    ]
}

/// The formula each built-in role starts with: (role, formula id, document).
pub(crate) fn builtin_formulas() -> [(Uuid, Uuid, Formula); 2] {
    [
        (IC_ROLE_ID, IC_FORMULA_ID, default_formula()),
        (MANAGER_ROLE_ID, MANAGER_FORMULA_ID, manager_formula()),
    ]
}

impl Catalog {
    pub(crate) fn create_role(&mut self, name: &str) -> Result<RoleRecord, StoreError> {
        let name = role_name(name)?;
        if self
            .roles
            .iter()
            .any(|role| role.name.eq_ignore_ascii_case(&name))
        {
            return Err(StoreError::NameTaken);
        }
        let role = RoleRecord {
            id: Uuid::now_v7(),
            name,
            formula_id: None,
        };
        self.roles.push(role.clone());
        Ok(role)
    }

    pub(crate) fn update_role(
        &mut self,
        id: Uuid,
        name: Option<&str>,
        formula: &FormulaLink,
    ) -> Result<RoleRecord, StoreError> {
        let Some(index) = self.roles.iter().position(|role| role.id == id) else {
            return Err(StoreError::Missing);
        };
        if let Some(name) = name {
            let name = role_name(name)?;
            if self
                .roles
                .iter()
                .any(|role| role.id != id && role.name.eq_ignore_ascii_case(&name))
            {
                return Err(StoreError::NameTaken);
            }
            self.roles[index].name = name;
        }
        if let FormulaLink::Set(formula_id) = formula {
            self.roles[index].formula_id = *formula_id;
        }
        Ok(self.roles[index].clone())
    }

    pub(crate) fn require_stored_formula(&self, id: Uuid, stored: bool) -> Result<(), StoreError> {
        if !self.roles.iter().any(|role| role.id == id) {
            return Err(StoreError::Missing);
        }
        if !stored {
            return Err(StoreError::UnknownFormula);
        }
        Ok(())
    }

    pub(crate) fn delete_role(&mut self, id: Uuid, on: NaiveDate) -> Result<(), StoreError> {
        if !self.roles.iter().any(|role| role.id == id) {
            return Err(StoreError::Missing);
        }
        let (rows, rule) = after_role_deleted(&self.assignments, &self.rule, id, on);
        self.assignments = rows;
        self.rule = rule;
        self.roles.retain(|role| role.id != id);
        Ok(())
    }

    pub(crate) fn set_main(
        &mut self,
        person_id: &str,
        role_id: Option<Uuid>,
        on: NaiveDate,
        run_published: bool,
    ) -> Result<(), StoreError> {
        let person_id = person_id.trim();
        if person_id.is_empty() {
            return Err(StoreError::Invalid);
        }
        if let Some(role_id) = role_id
            && !self.roles.iter().any(|role| role.id == role_id)
        {
            return Err(StoreError::Missing);
        }
        let resolved = ResolvedMain {
            person_id: person_id.to_owned(),
            role_id,
            source: Some(RoleSource::Admin),
        };
        self.assignments = apply_main_resolution(&self.assignments, &resolved, on, run_published);
        Ok(())
    }

    pub(crate) fn clear_main(&mut self, person_id: &str) -> Result<bool, StoreError> {
        let person_id = person_id.trim();
        if person_id.is_empty() {
            return Err(StoreError::Invalid);
        }
        let Some(row) = self.assignments.iter_mut().find(|row| {
            row.person_id == person_id
                && row.kind == RoleKind::Main
                && row.valid_to.is_none()
                && row.source == RoleSource::Admin
        }) else {
            return Ok(false);
        };
        row.source = RoleSource::Rule;
        Ok(true)
    }

    pub(crate) fn add_additional(
        &mut self,
        person_id: &str,
        role_id: Uuid,
        on: NaiveDate,
    ) -> Result<(), StoreError> {
        let person_id = person_id.trim();
        if person_id.is_empty() {
            return Err(StoreError::Invalid);
        }
        if !self.roles.iter().any(|role| role.id == role_id) {
            return Err(StoreError::Missing);
        }
        let open = self.assignments.iter().any(|row| {
            row.person_id == person_id
                && row.kind == RoleKind::Additional
                && row.role_id == Some(role_id)
                && row.valid_to.is_none()
        });
        if open {
            return Ok(());
        }
        self.assignments.push(PersonRole {
            id: Uuid::now_v7(),
            person_id: person_id.to_owned(),
            role_id: Some(role_id),
            kind: RoleKind::Additional,
            source: RoleSource::Admin,
            valid_from: Some(on),
            valid_to: None,
        });
        Ok(())
    }

    pub(crate) fn remove_additional(
        &mut self,
        person_id: &str,
        role_id: Uuid,
        on: NaiveDate,
    ) -> Result<(), StoreError> {
        let person_id = person_id.trim();
        let Some(row) = self.assignments.iter_mut().find(|row| {
            row.person_id == person_id
                && row.kind == RoleKind::Additional
                && row.role_id == Some(role_id)
                && row.valid_to.is_none()
        }) else {
            return Err(StoreError::Missing);
        };
        row.valid_to = Some(on);
        Ok(())
    }

    pub(crate) fn apply_resolutions(
        &mut self,
        resolved: &[ResolvedMain],
        on: NaiveDate,
        run_published: bool,
    ) {
        self.assignments =
            apply_run_resolutions(&self.assignments, resolved, &self.rule, on, run_published);
    }

    #[cfg(test)]
    pub(crate) fn save_assignments(&mut self, rows: Vec<PersonRole>) {
        self.assignments = rows;
    }
}

fn role_name(name: &str) -> Result<String, StoreError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(StoreError::Invalid);
    }
    Ok(name.to_owned())
}
