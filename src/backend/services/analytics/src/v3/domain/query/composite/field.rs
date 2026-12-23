use std::collections::BTreeSet;

use serde::Deserialize;

use super::CompositeError;
use crate::v3::domain::query::metric_query::{FieldLabel, Money, Unit, is_identifier};

const FEWEST_ADDENDS: usize = 2;

#[derive(Debug, Deserialize)]
#[serde(try_from = "RawField")]
pub(super) enum Field {
    Pick {
        as_name: String,
        alias: String,
        column: String,
        unit: Option<Unit>,
        label: Option<FieldLabel>,
        money: Option<Money>,
    },
    Ratio {
        as_name: String,
        numerator: String,
        denominator: String,
        percent: bool,
        unit: Option<Unit>,
        label: Option<FieldLabel>,
        money: Option<Money>,
    },
    Total {
        as_name: String,
        addends: Vec<String>,
        combine: Combine,
        unit: Option<Unit>,
        label: Option<FieldLabel>,
        money: Option<Money>,
    },
}

impl Field {
    pub(super) fn as_name(&self) -> &str {
        match self {
            Self::Pick { as_name, .. }
            | Self::Ratio { as_name, .. }
            | Self::Total { as_name, .. } => as_name,
        }
    }

    pub(super) fn unit(&self) -> Option<Unit> {
        match self {
            Self::Pick { unit, .. } | Self::Ratio { unit, .. } | Self::Total { unit, .. } => *unit,
        }
    }

    pub(super) fn label(&self) -> Option<&FieldLabel> {
        match self {
            Self::Pick { label, .. } | Self::Ratio { label, .. } | Self::Total { label, .. } => {
                label.as_ref()
            }
        }
    }

    pub(super) fn money(&self) -> Option<&Money> {
        match self {
            Self::Pick { money, .. } | Self::Ratio { money, .. } | Self::Total { money, .. } => {
                money.as_ref()
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Combine {
    Add,
    Subtract,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawField {
    as_name: String,
    #[serde(default)]
    field: Option<String>,
    #[serde(default)]
    divide: Option<[String; 2]>,
    #[serde(default)]
    add: Option<Vec<String>>,
    #[serde(default)]
    subtract: Option<[String; 2]>,
    #[serde(default)]
    percent: bool,
    #[serde(default)]
    unit: Option<Unit>,
    #[serde(default)]
    label: Option<FieldLabel>,
    #[serde(default)]
    money: Option<Money>,
}

impl TryFrom<RawField> for Field {
    type Error = CompositeError;

    fn try_from(raw: RawField) -> Result<Self, Self::Error> {
        if raw.money.is_some() && (raw.unit.is_some() || raw.percent) {
            return Err(CompositeError::Money(raw.as_name));
        }

        match (raw.field, raw.divide, raw.add, raw.subtract) {
            (Some(read), None, None, None) if !raw.percent => {
                let Some((alias, column)) = read.split_once('.') else {
                    return Err(CompositeError::Pick(read));
                };
                if !is_identifier(column) {
                    return Err(CompositeError::Pick(read));
                }

                Ok(Self::Pick {
                    as_name: raw.as_name,
                    alias: alias.to_owned(),
                    column: column.to_owned(),
                    unit: raw.unit,
                    label: raw.label,
                    money: raw.money,
                })
            }
            (None, Some([numerator, denominator]), None, None) => Ok(Self::Ratio {
                as_name: raw.as_name,
                numerator,
                denominator,
                percent: raw.percent,
                unit: raw.unit,
                label: raw.label,
                money: raw.money,
            }),
            (None, None, Some(addends), None) if !raw.percent => {
                if addends.len() < FEWEST_ADDENDS {
                    return Err(CompositeError::Addends(raw.as_name));
                }
                total(
                    raw.as_name,
                    addends,
                    Combine::Add,
                    raw.unit,
                    raw.label,
                    raw.money,
                )
            }
            (None, None, None, Some(terms)) if !raw.percent => total(
                raw.as_name,
                terms.into(),
                Combine::Subtract,
                raw.unit,
                raw.label,
                raw.money,
            ),
            (Some(_), None, None, None)
            | (None, None, Some(_), None)
            | (None, None, None, Some(_)) => Err(CompositeError::Percent(raw.as_name)),
            _ => Err(CompositeError::FieldShape(raw.as_name)),
        }
    }
}

fn total(
    as_name: String,
    addends: Vec<String>,
    combine: Combine,
    unit: Option<Unit>,
    label: Option<FieldLabel>,
    money: Option<Money>,
) -> Result<Field, CompositeError> {
    let mut named = BTreeSet::new();
    if let Some(name) = addends.iter().find(|name| !named.insert(name.as_str())) {
        return Err(CompositeError::AddedTwice {
            as_name,
            name: name.clone(),
        });
    }

    Ok(Field::Total {
        as_name,
        addends,
        combine,
        unit,
        label,
        money,
    })
}
