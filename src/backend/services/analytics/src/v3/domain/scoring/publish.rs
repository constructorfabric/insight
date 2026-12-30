use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::assemble::RosterPerson;
use super::calculate::{ENGINE_VERSION, Report};
use super::roles::{
    MainRoleRule, PersonField, PersonRole, ResolvedMain, RoleKind, RuleError,
    apply_run_resolutions, change_allowed, resolve_main_roles, score_assigned_roles,
};
use super::{Formula, InputPerson, NoValue};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RoleInput {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) formula: Option<Formula>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PreparedRun {
    #[serde(default)]
    pub(crate) engine_version: Option<u32>,
    pub(crate) from: NaiveDate,
    pub(crate) to: NaiveDate,
    pub(crate) compare_from: NaiveDate,
    pub(crate) compare_to: NaiveDate,
    pub(crate) roster: Vec<RosterPerson>,
    pub(crate) assignments: Vec<PersonRole>,
    pub(crate) reports: Vec<RoleReport>,
}

#[derive(Debug)]
pub(crate) struct PlannedRun {
    pub(crate) run: PreparedRun,
    pub(crate) resolutions: Vec<ResolvedMain>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct RoleReport {
    pub(crate) role_id: Uuid,
    pub(crate) report: Report,
}

pub(crate) struct RunBuild<'a> {
    pub(crate) from: NaiveDate,
    pub(crate) to: NaiveDate,
    pub(crate) compare_from: NaiveDate,
    pub(crate) compare_to: NaiveDate,
    pub(crate) roster: &'a [RosterPerson],
    pub(crate) roster_by_role: &'a HashMap<Uuid, Vec<InputPerson>>,
    pub(crate) prior_by_role: &'a HashMap<Uuid, Vec<InputPerson>>,
    pub(crate) fields: &'a HashMap<String, String>,
    pub(crate) rule: &'a MainRoleRule,
    pub(crate) roles: &'a [RoleInput],
    pub(crate) existing: &'a [PersonRole],
    pub(crate) on: NaiveDate,
    pub(crate) run_published: bool,
    pub(crate) rules: &'a HashMap<Uuid, HashMap<String, NoValue>>,
}

pub(crate) fn prepare_run(build: &RunBuild<'_>) -> Result<PlannedRun, RuleError> {
    let from = build.from;
    let to = build.to;
    let compare_from = build.compare_from;
    let compare_to = build.compare_to;
    let on = build.on;
    let roster = build.roster;
    let roster_by_role = build.roster_by_role;
    let prior_by_role = build.prior_by_role;
    let fields = build.fields;
    let rule = build.rule;
    let roles = build.roles;
    let existing = build.existing;
    let run_published = build.run_published;
    let people: Vec<PersonField> = roster
        .iter()
        .map(|person| PersonField {
            person_id: person.id.clone(),
            value: fields.get(&person.id).cloned(),
        })
        .collect();
    let resolutions = resolve_main_roles(rule, &people, &[])?;
    let assignments = apply_run_resolutions(existing, &resolutions, rule, on, run_published);
    let fresh = fresh_pairs(&assignments, from);
    let scored = score_assigned_roles(
        &roles
            .iter()
            .map(|role| (role.id, role.formula.as_ref()))
            .collect::<Vec<_>>(),
        roster_by_role,
        prior_by_role,
        &assignments,
        &fresh,
        build.rules,
    )?;
    let run = PreparedRun {
        engine_version: Some(ENGINE_VERSION),
        from,
        to,
        compare_from,
        compare_to,
        roster: roster.to_vec(),
        assignments,
        reports: scored
            .into_iter()
            .map(|role| RoleReport {
                role_id: role.role_id,
                report: role.report,
            })
            .collect(),
    };

    Ok(PlannedRun { run, resolutions })
}

fn fresh_pairs(rows: &[PersonRole], window_start: NaiveDate) -> HashSet<(String, Uuid)> {
    rows.iter()
        .filter(|row| {
            row.valid_to.is_none()
                && row.role_id.is_some()
                && !change_allowed(row.valid_from, window_start)
        })
        .filter_map(|row| row.role_id.map(|role| (row.person_id.clone(), role)))
        .collect()
}

pub(crate) fn open_main<'a>(rows: &'a [PersonRole], person: &str) -> Option<&'a PersonRole> {
    rows.iter()
        .find(|row| row.person_id == person && row.kind == RoleKind::Main && row.valid_to.is_none())
}

pub(crate) fn main_role_id(rows: &[PersonRole], person: &str) -> Option<Uuid> {
    open_main(rows, person).and_then(|row| row.role_id)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ReportChoice<'a> {
    Found { role: Uuid, report: &'a Report },
    NotScored,
    UnknownRole,
}

pub(crate) fn select_report<'a>(
    viewed: &'a [(Uuid, Report)],
    assignments: &[PersonRole],
    person: Option<&str>,
    selected: Option<Uuid>,
    live: &HashSet<Uuid>,
) -> ReportChoice<'a> {
    let role = selected.or_else(|| person.and_then(|person| main_role_id(assignments, person)));
    let Some(role) = role else {
        return ReportChoice::NotScored;
    };

    match viewed.iter().find(|(id, _)| *id == role) {
        Some((_, report)) => ReportChoice::Found { role, report },
        None if selected.is_some() && !live.contains(&role) => ReportChoice::UnknownRole,
        None => ReportChoice::NotScored,
    }
}

pub(crate) fn suppress_scores(
    rows: &[PersonRole],
    person: &str,
    live_roles: &HashSet<Uuid>,
) -> bool {
    match open_main(rows, person) {
        Some(row) => row.role_id.is_none_or(|id| !live_roles.contains(&id)),
        None => true,
    }
}
