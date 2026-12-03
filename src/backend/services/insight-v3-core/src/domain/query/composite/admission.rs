use std::collections::BTreeSet;

use crate::domain::kinds::dataset::declaration::BUCKET_COLUMN;
use crate::domain::query::metric_query::{ColumnKind, MetricQuery, Unit};

use super::{Alias, Composite, CompositeError, Field};

#[derive(Debug)]
pub(crate) struct Candidate<'a> {
    pub(crate) alias: &'a Alias,
    pub(crate) query: &'a MetricQuery,
    pub(crate) kinds: Vec<(String, ColumnKind)>,
    pub(crate) dated: bool,
}

#[derive(Debug)]
pub(crate) struct Admitted {
    dated: bool,
    kinds: Vec<(String, ColumnKind)>,
    units: Vec<(String, Option<Unit>)>,
}

impl Admitted {
    pub(crate) fn dated(&self) -> bool {
        self.dated
    }

    pub(crate) fn column_kinds(&self, clocked: bool) -> Vec<(String, ColumnKind)> {
        let mut kinds = Vec::with_capacity(self.kinds.len() + usize::from(clocked));
        if clocked {
            kinds.push((BUCKET_COLUMN.to_owned(), ColumnKind::Date));
        }
        kinds.extend(self.kinds.iter().cloned());

        kinds
    }

    pub(crate) fn held_unit(&self, field: &str) -> Option<Unit> {
        unit_held(&self.units, field)
    }
}

impl Composite {
    pub(crate) fn admit(&self, children: &[Candidate<'_>]) -> Result<Admitted, CompositeError> {
        let keys: BTreeSet<&str> = self.group_by.iter().map(String::as_str).collect();
        for child in children {
            one_row_per_key(child, &keys)?;
        }

        let Some((first, rest)) = children.split_first() else {
            return Err(CompositeError::Count(0));
        };
        for child in rest {
            for key in &self.group_by {
                let theirs = kind_of(&child.kinds, key);
                let ours = kind_of(&first.kinds, key);
                if theirs != ours {
                    return Err(CompositeError::KeyKind {
                        key: key.clone(),
                        alias: child.alias.as_str().to_owned(),
                        first: first.alias.as_str().to_owned(),
                    });
                }
            }
            if child.dated != first.dated {
                let (dated, undated) = if child.dated {
                    (child, first)
                } else {
                    (first, child)
                };
                return Err(CompositeError::Clocks {
                    dated: dated.alias.as_str().to_owned(),
                    undated: undated.alias.as_str().to_owned(),
                });
            }
        }

        let mut kinds = Vec::with_capacity(self.group_by.len() + self.fields.len());
        for key in &self.group_by {
            let Some(kind) = kind_of(&first.kinds, key) else {
                return Err(keys_differ(first, &keys));
            };
            kinds.push((key.clone(), kind));
        }
        let mut units: Vec<(String, Option<Unit>)> = Vec::with_capacity(self.fields.len());
        for field in &self.fields {
            let (kind, read_unit) = match field {
                Field::Pick { alias, column, .. } => value_of(children, &keys, alias, column)?,
                Field::Ratio { .. } => (ColumnKind::Number, None),
                Field::Total {
                    as_name, addends, ..
                } => (
                    ColumnKind::Number,
                    added_unit(as_name, addends, &kinds, &units)?,
                ),
            };
            if field.unit().is_some() && kind != ColumnKind::Number {
                return Err(CompositeError::Unit(field.as_name().to_owned()));
            }
            kinds.push((field.as_name().to_owned(), kind));
            // INVARIANT: a `unit` on a field changes the label of the value, not the value.
            units.push((field.as_name().to_owned(), read_unit.or(field.unit())));
        }

        Ok(Admitted {
            dated: first.dated,
            kinds,
            units,
        })
    }
}

fn one_row_per_key(child: &Candidate<'_>, keys: &BTreeSet<&str>) -> Result<(), CompositeError> {
    let alias = child.alias.as_str();
    if !child.query.groups_its_rows() {
        return Err(CompositeError::Unaggregated(alias.to_owned()));
    }
    if child.query.names_a_limit() {
        return Err(CompositeError::Limited(alias.to_owned()));
    }
    if child.query.names_a_top() {
        return Err(CompositeError::Topped(alias.to_owned()));
    }

    if &keys_of(child.query) != keys {
        return Err(keys_differ(child, keys));
    }

    Ok(())
}

fn keys_of(query: &MetricQuery) -> BTreeSet<&str> {
    query
        .groups()
        .iter()
        .map(String::as_str)
        .filter(|group| *group != BUCKET_COLUMN)
        .collect()
}

fn keys_differ(child: &Candidate<'_>, keys: &BTreeSet<&str>) -> CompositeError {
    CompositeError::Keys {
        alias: child.alias.as_str().to_owned(),
        theirs: listed(&keys_of(child.query)),
        ours: listed(keys),
    }
}

fn value_of(
    children: &[Candidate<'_>],
    keys: &BTreeSet<&str>,
    alias: &str,
    column: &str,
) -> Result<(ColumnKind, Option<Unit>), CompositeError> {
    let Some(child) = children.iter().find(|child| child.alias.as_str() == alias) else {
        return Err(CompositeError::Unread(alias.to_owned()));
    };
    let values: BTreeSet<&str> = child
        .query
        .output_names()
        .into_iter()
        .filter(|name| !keys.contains(name))
        .collect();

    match kind_of(&child.kinds, column) {
        Some(kind) if values.contains(column) => Ok((kind, child.query.unit_of(column))),
        Some(_) | None => Err(CompositeError::NotAValue {
            alias: alias.to_owned(),
            column: column.to_owned(),
            values: listed(&values),
        }),
    }
}

fn added_unit(
    as_name: &str,
    addends: &[String],
    kinds: &[(String, ColumnKind)],
    units: &[(String, Option<Unit>)],
) -> Result<Option<Unit>, CompositeError> {
    if let Some(name) = addends
        .iter()
        .find(|name| kind_of(kinds, name) != Some(ColumnKind::Number))
    {
        return Err(CompositeError::NotANumber {
            as_name: as_name.to_owned(),
            name: name.clone(),
        });
    }

    let Some((first, rest)) = addends.split_first() else {
        return Ok(None);
    };
    let first_unit = unit_held(units, first);
    if let Some(other) = rest
        .iter()
        .find(|name| unit_held(units, name) != first_unit)
    {
        return Err(CompositeError::Units {
            as_name: as_name.to_owned(),
            first: first.clone(),
            first_unit: unit_named(first_unit),
            other: other.clone(),
            other_unit: unit_named(unit_held(units, other)),
        });
    }

    Ok(first_unit)
}

fn unit_held(units: &[(String, Option<Unit>)], field: &str) -> Option<Unit> {
    units
        .iter()
        .find(|(named, _)| named == field)
        .and_then(|(_, unit)| *unit)
}

fn unit_named(unit: Option<Unit>) -> String {
    unit.map_or("no unit", Unit::as_str).to_owned()
}

fn kind_of(kinds: &[(String, ColumnKind)], column: &str) -> Option<ColumnKind> {
    kinds
        .iter()
        .find(|(name, _)| name == column)
        .map(|(_, kind)| *kind)
}

fn listed(names: &BTreeSet<&str>) -> String {
    if names.is_empty() {
        return "nothing".to_owned();
    }

    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}
