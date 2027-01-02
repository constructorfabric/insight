use std::collections::BTreeSet;

use crate::v3::domain::kinds::dataset::declaration::BUCKET_COLUMN;
use crate::v3::domain::query::metric_query::{
    ColumnKind, Currency, MetricQuery, Money, Output, Unit,
};
use crate::v3::domain::query::time_window::Grain;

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
    grain: Option<Grain>,
    kinds: Vec<(String, ColumnKind)>,
    units: Vec<(String, Option<Unit>)>,
    currencies: Vec<(String, Option<Currency>)>,
}

impl Admitted {
    pub(crate) fn dated(&self) -> bool {
        self.dated
    }

    pub(crate) fn grain(&self) -> Option<Grain> {
        self.grain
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

    pub(crate) fn held_currency(&self, field: &str) -> Option<&Currency> {
        currency_held(&self.currencies, field)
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
        let mut currencies: Vec<(String, Option<Currency>)> = Vec::with_capacity(self.fields.len());
        for field in &self.fields {
            let (kind, read_unit, read_currency) = match field {
                Field::Pick { alias, column, .. } => value_of(children, &keys, alias, column)?,
                Field::Ratio { .. } => (
                    ColumnKind::Number,
                    None,
                    divided_currency(field, &currencies),
                ),
                Field::Total {
                    as_name, addends, ..
                } => (
                    ColumnKind::Number,
                    added_unit(as_name, addends, &kinds, &units)?,
                    added_currency(as_name, addends, &currencies)?,
                ),
            };
            if field.unit().is_some() && kind != ColumnKind::Number {
                return Err(CompositeError::Unit(field.as_name().to_owned()));
            }
            let money_on_text = field.money().is_some() && kind != ColumnKind::Number;
            if money_on_text || mixes_money(field, children) {
                return Err(CompositeError::Money(field.as_name().to_owned()));
            }
            money_fits(field, read_currency.as_ref(), &currencies)?;
            kinds.push((field.as_name().to_owned(), kind));
            // INVARIANT: a `unit` on a field changes the label of the value, not the value.
            units.push((field.as_name().to_owned(), read_unit.or(field.unit())));
            let named_currency = field.money().map(Money::currency).cloned();
            currencies.push((field.as_name().to_owned(), read_currency.or(named_currency)));
        }

        Ok(Admitted {
            dated: first.dated,
            grain: pinned_grain(children)?,
            kinds,
            units,
            currencies,
        })
    }
}

fn divided_currency(field: &Field, currencies: &[(String, Option<Currency>)]) -> Option<Currency> {
    let Field::Ratio {
        numerator,
        denominator,
        percent: false,
        unit: None,
        ..
    } = field
    else {
        return None;
    };

    match (
        currency_held(currencies, numerator),
        currency_held(currencies, denominator),
    ) {
        (Some(currency), None) => Some(currency.clone()),
        (Some(_) | None, Some(_)) | (None, None) => None,
    }
}

fn pinned_grain(children: &[Candidate<'_>]) -> Result<Option<Grain>, CompositeError> {
    let mut pinned: Option<(&Candidate<'_>, Grain)> = None;
    for child in children {
        let Some(grain) = child.query.pinned_grain() else {
            continue;
        };
        match pinned {
            Some((first, held)) if held != grain => {
                return Err(CompositeError::Grains {
                    first: first.alias.as_str().to_owned(),
                    first_grain: held.name(),
                    other: child.alias.as_str().to_owned(),
                    other_grain: grain.name(),
                });
            }
            Some(_) => {}
            None => pinned = Some((child, grain)),
        }
    }

    Ok(pinned.map(|(_, grain)| grain))
}

fn mixes_money(field: &Field, children: &[Candidate<'_>]) -> bool {
    let (read, read_money) = match field {
        Field::Pick { alias, column, .. } => {
            let child = children.iter().find(|child| child.alias.as_str() == alias);
            (
                child.and_then(|child| child.query.output(column, None)),
                child.is_some_and(|child| child.query.currency_of(column).is_some()),
            )
        }
        Field::Ratio { .. } | Field::Total { .. } => (None, false),
    };
    let money = field.money().is_some() || read_money;
    let unit = field.unit().is_some() || read.and_then(Output::unit).is_some();
    let percent = read.is_some_and(Output::percent);

    money && (unit || percent)
}

fn money_fits(
    field: &Field,
    read_currency: Option<&Currency>,
    currencies: &[(String, Option<Currency>)],
) -> Result<(), CompositeError> {
    let Some(money) = field.money() else {
        return Ok(());
    };
    let fitted = match field {
        Field::Pick { .. } | Field::Total { .. } => money.fits_over(read_currency),
        Field::Ratio {
            numerator,
            denominator,
            ..
        } => money.fits_over(
            [numerator, denominator]
                .into_iter()
                .filter_map(|name| currency_held(currencies, name)),
        ),
    };

    fitted.map_err(|conflict| CompositeError::MoneyConflict {
        as_name: field.as_name().to_owned(),
        conflict,
    })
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
) -> Result<(ColumnKind, Option<Unit>, Option<Currency>), CompositeError> {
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
        Some(kind) if values.contains(column) => {
            let currency = child.query.currency_of(column).cloned();

            Ok((kind, child.query.unit_of(column), currency))
        }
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

fn added_currency(
    as_name: &str,
    addends: &[String],
    currencies: &[(String, Option<Currency>)],
) -> Result<Option<Currency>, CompositeError> {
    let Some((first, rest)) = addends.split_first() else {
        return Ok(None);
    };
    let first_currency = currency_held(currencies, first);
    if let Some(other) = rest
        .iter()
        .find(|name| currency_held(currencies, name) != first_currency)
    {
        return Err(CompositeError::Currencies {
            as_name: as_name.to_owned(),
            first: first.clone(),
            first_currency: currency_named(first_currency),
            other: other.clone(),
            other_currency: currency_named(currency_held(currencies, other)),
        });
    }

    Ok(first_currency.cloned())
}

fn currency_held<'c>(
    currencies: &'c [(String, Option<Currency>)],
    field: &str,
) -> Option<&'c Currency> {
    currencies
        .iter()
        .find(|(named, _)| named == field)
        .and_then(|(_, currency)| currency.as_ref())
}

fn currency_named(currency: Option<&Currency>) -> String {
    currency.map_or("no currency", Currency::as_str).to_owned()
}

fn unit_held(units: &[(String, Option<Unit>)], field: &str) -> Option<Unit> {
    units
        .iter()
        .find(|(named, _)| named == field)
        .and_then(|(_, unit)| *unit)
}

fn unit_named(unit: Option<Unit>) -> &'static str {
    unit.map_or("no unit", Unit::as_str)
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
