use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::calculate::{Report, ScoreError, score};
use super::{Formula, InputPerson, NoValue};

const MAX_REGEX: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum RuleError {
    #[error("case {case} is not a valid regex")]
    InvalidRegex { case: usize },
    #[error("case {case} is empty")]
    EmptyRegex { case: usize },
    #[error(transparent)]
    Score(#[from] ScoreError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MainRoleRule {
    pub(crate) id: Uuid,
    pub(crate) source: Option<String>,
    pub(crate) field: Option<String>,
    pub(crate) cases: Vec<RoleCase>,
    pub(crate) default_role_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoleCase {
    pub(crate) regex: String,
    pub(crate) role_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PersonField {
    pub(crate) person_id: String,
    pub(crate) value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AdminMain {
    pub(crate) person_id: String,
    pub(crate) role_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RoleSource {
    Admin,
    Rule,
    Default,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RoleKind {
    Main,
    Additional,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedMain {
    pub(crate) person_id: String,
    pub(crate) role_id: Option<Uuid>,
    pub(crate) source: Option<RoleSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PersonRole {
    pub(crate) id: Uuid,
    pub(crate) person_id: String,
    pub(crate) role_id: Option<Uuid>,
    pub(crate) kind: RoleKind,
    pub(crate) source: RoleSource,
    pub(crate) valid_from: Option<NaiveDate>,
    pub(crate) valid_to: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RoleScore {
    pub(crate) role_id: Uuid,
    pub(crate) report: Report,
}

pub(crate) fn normalize_rule(rule: &mut MainRoleRule) -> Result<(), RuleError> {
    rule.source = blank_to_none(rule.source.take());
    rule.field = blank_to_none(rule.field.take());
    for (index, case) in rule.cases.iter_mut().enumerate() {
        let pattern = case.regex.trim();
        if pattern.is_empty() {
            return Err(RuleError::EmptyRegex { case: index + 1 });
        }
        if pattern.chars().count() > MAX_REGEX {
            return Err(RuleError::InvalidRegex { case: index + 1 });
        }
        if RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()
            .is_err()
        {
            return Err(RuleError::InvalidRegex { case: index + 1 });
        }
        case.regex = pattern.to_owned();
    }
    Ok(())
}

pub(crate) fn resolve_main_roles(
    rule: &MainRoleRule,
    people: &[PersonField],
    admin: &[AdminMain],
) -> Result<Vec<ResolvedMain>, RuleError> {
    let mut check = rule.clone();
    normalize_rule(&mut check)?;
    let compiled = compile_cases(&check)?;
    let admin_by_person = admin_index(admin);
    let mut resolved = Vec::with_capacity(people.len());
    for person in people {
        resolved.push(resolve_one(&check, &compiled, person, &admin_by_person));
    }
    Ok(resolved)
}

pub(crate) fn change_allowed(valid_from: Option<NaiveDate>, window_start: NaiveDate) -> bool {
    valid_from.is_none_or(|date| date <= window_start)
}

pub(crate) fn apply_main_resolution(
    rows: &[PersonRole],
    resolved: &ResolvedMain,
    on: NaiveDate,
    run_published: bool,
) -> Vec<PersonRole> {
    let mut next = rows.to_vec();
    let mut mains = MainRows::of(&next);

    mains.apply(&mut next, resolved, on, run_published);
    next
}

pub(crate) fn apply_run_resolutions(
    rows: &[PersonRole],
    resolved: &[ResolvedMain],
    rule: &MainRoleRule,
    on: NaiveDate,
    run_published: bool,
) -> Vec<PersonRole> {
    let mut next = rows.to_vec();
    let mut mains = MainRows::of(&next);

    for item in resolved {
        if mains.admin_holds(&next, &item.person_id) || !rule_gives(rule, item) {
            continue;
        }
        mains.apply(&mut next, item, on, run_published);
    }
    next
}

#[derive(Debug, Default)]
struct MainRows {
    open: HashMap<String, Vec<usize>>,
    held: HashSet<String>,
}

impl MainRows {
    fn of(rows: &[PersonRole]) -> Self {
        let mut mains = Self::default();
        for (index, row) in rows.iter().enumerate() {
            if row.kind != RoleKind::Main {
                continue;
            }
            if !mains.held.contains(&row.person_id) {
                mains.held.insert(row.person_id.clone());
            }
            if row.valid_to.is_none() {
                mains.opened(&row.person_id, index);
            }
        }
        mains
    }

    fn first_open(&self, person: &str) -> Option<usize> {
        self.open.get(person).and_then(|rows| rows.first().copied())
    }

    fn admin_holds(&self, rows: &[PersonRole], person: &str) -> bool {
        self.first_open(person)
            .is_some_and(|index| rows[index].source == RoleSource::Admin)
    }

    fn opened(&mut self, person: &str, index: usize) {
        match self.open.get_mut(person) {
            Some(rows) => rows.push(index),
            None => {
                self.open.insert(person.to_owned(), vec![index]);
            }
        }
    }

    fn closed_first(&mut self, person: &str) {
        if let Some(rows) = self.open.get_mut(person)
            && !rows.is_empty()
        {
            rows.remove(0);
        }
    }

    fn apply(
        &mut self,
        rows: &mut Vec<PersonRole>,
        resolved: &ResolvedMain,
        on: NaiveDate,
        run_published: bool,
    ) {
        let person = resolved.person_id.as_str();
        let open = self.first_open(person);
        if let Some(index) = open
            && rows[index].role_id == resolved.role_id
        {
            if let Some(source) = resolved.source {
                rows[index].source = source;
            }
            return;
        }
        if let Some(index) = open {
            rows[index].valid_to = Some(on);
            self.closed_first(person);
        }
        let Some(source) = resolved.source else {
            return;
        };

        let first = !self.held.contains(person);
        rows.push(PersonRole {
            id: Uuid::now_v7(),
            person_id: person.to_owned(),
            role_id: resolved.role_id,
            kind: RoleKind::Main,
            source,
            valid_from: if first && !run_published {
                None
            } else {
                Some(on)
            },
            valid_to: None,
        });
        self.opened(person, rows.len() - 1);
        if first {
            self.held.insert(person.to_owned());
        }
    }
}

pub(crate) fn after_role_deleted(
    rows: &[PersonRole],
    current: &MainRoleRule,
    removed: Uuid,
    on: NaiveDate,
) -> (Vec<PersonRole>, MainRoleRule) {
    let mut next = rows.to_vec();
    let mut lose_main = Vec::new();
    for row in &mut next {
        if row.valid_to.is_some() || row.role_id != Some(removed) {
            continue;
        }
        row.valid_to = Some(on);
        if row.kind == RoleKind::Main {
            lose_main.push(row.person_id.clone());
        }
    }
    lose_main.sort();
    lose_main.dedup();
    for person_id in lose_main {
        next.push(PersonRole {
            id: Uuid::now_v7(),
            person_id,
            role_id: None,
            kind: RoleKind::Main,
            source: RoleSource::Admin,
            valid_from: Some(on),
            valid_to: None,
        });
    }
    let mut kept = current.clone();
    kept.cases.retain(|case| case.role_id != removed);
    if kept.default_role_id == Some(removed) {
        kept.default_role_id = None;
    }
    (next, kept)
}

pub(crate) fn peers_of(rows: &[PersonRole], role: Uuid) -> HashSet<String> {
    let mut mains = HashSet::new();
    let mut additional = HashSet::new();
    for row in rows {
        if row.valid_to.is_some() {
            continue;
        }
        match row.kind {
            RoleKind::Main => {
                if row.role_id.is_some() {
                    mains.insert(row.person_id.clone());
                }
                if row.role_id == Some(role) {
                    additional.insert(row.person_id.clone());
                }
            }
            RoleKind::Additional => {
                if row.role_id == Some(role) {
                    additional.insert(row.person_id.clone());
                }
            }
        }
    }
    additional.retain(|person| mains.contains(person));
    additional
}

pub(crate) fn score_assigned_roles(
    roles: &[(Uuid, Option<&Formula>)],
    people: &HashMap<Uuid, Vec<InputPerson>>,
    prior: &HashMap<Uuid, Vec<InputPerson>>,
    rows: &[PersonRole],
    fresh: &HashSet<(String, Uuid)>,
    resolved: &HashMap<Uuid, HashMap<String, NoValue>>,
) -> Result<Vec<RoleScore>, ScoreError> {
    let mut scored = Vec::new();
    for (role_id, formula) in roles {
        let Some(formula) = formula else {
            continue;
        };
        let peers = peers_of(rows, *role_id);
        let now = in_peers(people.get(role_id).map_or(&[], Vec::as_slice), &peers);
        let earlier = in_peers(prior.get(role_id).map_or(&[], Vec::as_slice), &peers);
        let mut blocked = HashSet::new();
        for (person, role) in fresh {
            if role == role_id {
                blocked.insert(person.clone());
            }
        }
        let Some(role_rules) = resolved.get(role_id) else {
            return Err(ScoreError::MissingRoleRules(role_id.to_string()));
        };
        scored.push(RoleScore {
            role_id: *role_id,
            report: score(formula, &now, &earlier, &blocked, role_rules)?,
        });
    }
    Ok(scored)
}

fn in_peers(people: &[InputPerson], peers: &HashSet<String>) -> Vec<InputPerson> {
    people
        .iter()
        .filter(|person| peers.contains(&person.id))
        .cloned()
        .collect()
}

fn resolve_one(
    rule: &MainRoleRule,
    cases: &[CompiledCase],
    person: &PersonField,
    admin: &HashMap<&str, Option<Uuid>>,
) -> ResolvedMain {
    if let Some(role_id) = admin.get(person.person_id.as_str()) {
        return ResolvedMain {
            person_id: person.person_id.clone(),
            role_id: *role_id,
            source: Some(RoleSource::Admin),
        };
    }
    if rule.field.is_some()
        && let Some(value) = person.value.as_deref()
        && let Some(role_id) = first_match(cases, value)
    {
        return ResolvedMain {
            person_id: person.person_id.clone(),
            role_id: Some(role_id),
            source: Some(RoleSource::Rule),
        };
    }
    if let Some(role_id) = rule.default_role_id {
        return ResolvedMain {
            person_id: person.person_id.clone(),
            role_id: Some(role_id),
            source: Some(RoleSource::Default),
        };
    }
    ResolvedMain {
        person_id: person.person_id.clone(),
        role_id: None,
        source: None,
    }
}

struct CompiledCase {
    pattern: regex::Regex,
    role_id: Uuid,
}

fn compile_cases(rule: &MainRoleRule) -> Result<Vec<CompiledCase>, RuleError> {
    let mut compiled = Vec::with_capacity(rule.cases.len());
    for (index, case) in rule.cases.iter().enumerate() {
        let pattern = RegexBuilder::new(&case.regex)
            .case_insensitive(true)
            .build()
            .map_err(|_| RuleError::InvalidRegex { case: index + 1 })?;
        compiled.push(CompiledCase {
            pattern,
            role_id: case.role_id,
        });
    }
    Ok(compiled)
}

fn first_match(cases: &[CompiledCase], value: &str) -> Option<Uuid> {
    cases
        .iter()
        .find(|case| case.pattern.is_match(value))
        .map(|case| case.role_id)
}

fn admin_index(admin: &[AdminMain]) -> HashMap<&str, Option<Uuid>> {
    let mut index = HashMap::new();
    for entry in admin {
        index.insert(entry.person_id.as_str(), entry.role_id);
    }
    index
}

fn rule_gives(rule: &MainRoleRule, resolved: &ResolvedMain) -> bool {
    match resolved.source {
        Some(RoleSource::Admin) => false,
        Some(RoleSource::Rule) => rule
            .cases
            .iter()
            .any(|case| Some(case.role_id) == resolved.role_id),
        Some(RoleSource::Default) => rule.default_role_id == resolved.role_id,
        None => true,
    }
}

fn blank_to_none(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    })
}
