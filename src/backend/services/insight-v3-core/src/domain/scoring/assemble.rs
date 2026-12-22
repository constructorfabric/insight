use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Formula, InputPerson, source_key};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RosterPerson {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RawValue {
    pub(crate) person: String,
    pub(crate) key: String,
    pub(crate) value: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NoSourceRows {
    pub(crate) person: String,
    pub(crate) key: String,
}

struct Wanted<'a> {
    id: &'a str,
    key: String,
}

fn assemble(
    formula: &Formula,
    roster: &[RosterPerson],
    values: &[RawValue],
    absent: &[NoSourceRows],
) -> Vec<InputPerson> {
    let mut by_person: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    for value in values {
        if !value.value.is_finite() {
            continue;
        }
        by_person
            .entry(value.person.as_str())
            .or_default()
            .insert(value.key.as_str(), value.value);
    }
    let mut absent_by_person: HashMap<&str, HashSet<&str>> = HashMap::new();
    for row in absent {
        absent_by_person
            .entry(row.person.as_str())
            .or_default()
            .insert(row.key.as_str());
    }

    let wanted = wanted_metrics(formula);
    roster_of(roster)
        .into_iter()
        .map(|person| {
            let values = take(&wanted, by_person.get(person.id.as_str()));
            let no_source_rows = absent_ids(&wanted, absent_by_person.get(person.id.as_str()));
            InputPerson {
                id: person.id,
                name: person.name,
                values,
                no_source_rows,
            }
        })
        .collect()
}

pub(crate) fn assemble_by_role(
    formulas: &[(Uuid, &Formula)],
    roster: &[RosterPerson],
    values: &[RawValue],
    absent: &[NoSourceRows],
) -> HashMap<Uuid, Vec<InputPerson>> {
    formulas
        .iter()
        .map(|(role, formula)| (*role, assemble(formula, roster, values, absent)))
        .collect()
}

pub(crate) fn roster_of(roster: &[RosterPerson]) -> Vec<RosterPerson> {
    let mut seen = HashSet::new();
    roster
        .iter()
        .filter(|person| seen.insert(person.id.as_str()))
        .map(|person| {
            let name = person.name.trim();
            RosterPerson {
                id: person.id.clone(),
                name: if name.is_empty() {
                    person.id.clone()
                } else {
                    name.to_owned()
                },
            }
        })
        .collect()
}

fn wanted_metrics(formula: &Formula) -> Vec<Wanted<'_>> {
    formula
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.metrics)
        .map(|metric| Wanted {
            id: metric.id.as_str(),
            key: source_key(&metric.source),
        })
        .collect()
}

fn absent_ids(wanted: &[Wanted<'_>], absent: Option<&HashSet<&str>>) -> BTreeSet<String> {
    let Some(absent) = absent else {
        return BTreeSet::new();
    };
    wanted
        .iter()
        .filter(|item| absent.contains(item.key.as_str()))
        .map(|item| item.id.to_owned())
        .collect()
}

fn take(wanted: &[Wanted<'_>], found: Option<&HashMap<&str, f64>>) -> BTreeMap<String, f64> {
    let mut values = BTreeMap::new();
    let Some(found) = found else {
        return values;
    };
    for item in wanted {
        if let Some(value) = found.get(item.key.as_str()) {
            values.insert(item.id.to_owned(), *value);
        }
    }
    values
}
