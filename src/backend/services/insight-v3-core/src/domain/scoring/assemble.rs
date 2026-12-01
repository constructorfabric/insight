use std::collections::{BTreeMap, HashMap};

use super::{ContextSource, InputPerson, ScoringConfig, ValueFormat, source_key};

#[derive(Debug, Clone, PartialEq, Eq)]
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

struct Wanted<'a> {
    id: &'a str,
    key: String,
}

pub(crate) fn assemble(
    config: &ScoringConfig,
    roster: &[RosterPerson],
    values: &[RawValue],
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

    let factors = wanted_factors(config);
    let context = wanted_context(config);
    let mut people = Vec::with_capacity(roster.len());
    let mut seen = HashMap::<&str, usize>::new();
    for person in roster {
        let id = person.id.as_str();
        if seen.contains_key(id) {
            continue;
        }
        seen.insert(id, people.len());
        let found = by_person.get(id);
        let name = person.name.trim();
        people.push(InputPerson {
            id: person.id.clone(),
            name: if name.is_empty() {
                person.id.clone()
            } else {
                name.to_owned()
            },
            factors: take(&factors, found),
            context: take_context(&context, found),
        });
    }
    people
}

fn wanted_factors(config: &ScoringConfig) -> Vec<Wanted<'_>> {
    config
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.factors)
        .map(|factor| Wanted {
            id: factor.id.as_str(),
            key: source_key(&factor.source),
        })
        .collect()
}

enum WantedContext<'a> {
    Value {
        id: &'a str,
        key: String,
    },
    Ratio {
        id: &'a str,
        numerator: String,
        denominator: String,
        percent: bool,
    },
}

fn wanted_context(config: &ScoringConfig) -> Vec<WantedContext<'_>> {
    config
        .context
        .iter()
        .map(|metric| match &metric.source {
            ContextSource::Value { source } => WantedContext::Value {
                id: metric.id.as_str(),
                key: source_key(source),
            },
            ContextSource::Ratio {
                numerator,
                denominator,
            } => WantedContext::Ratio {
                id: metric.id.as_str(),
                numerator: source_key(numerator),
                denominator: source_key(denominator),
                percent: metric.format == ValueFormat::Percent,
            },
        })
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

fn take_context(
    wanted: &[WantedContext<'_>],
    found: Option<&HashMap<&str, f64>>,
) -> BTreeMap<String, f64> {
    let mut values = BTreeMap::new();
    let Some(found) = found else {
        return values;
    };
    for item in wanted {
        match item {
            WantedContext::Value { id, key } => {
                if let Some(value) = found.get(key.as_str()) {
                    values.insert((*id).to_owned(), *value);
                }
            }
            WantedContext::Ratio {
                id,
                numerator,
                denominator,
                percent,
            } => {
                let (Some(top), Some(bottom)) = (
                    found.get(numerator.as_str()),
                    found.get(denominator.as_str()),
                ) else {
                    continue;
                };
                if *bottom == 0.0 {
                    continue;
                }
                let ratio = top / bottom;
                let shown = if *percent { ratio * 100.0 } else { ratio };
                if shown.is_finite() {
                    values.insert((*id).to_owned(), shown);
                }
            }
        }
    }
    values
}
