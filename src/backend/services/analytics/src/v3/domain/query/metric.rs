use std::collections::BTreeMap;

use serde_json::Value;

use crate::v3::domain::query::composite::Composite;
use crate::v3::domain::query::metric_query::{FieldLabel, MetricQuery, Ranking};

pub(crate) const COMBINE_KEY: &str = "combine";

#[derive(Debug)]
pub(crate) enum Metric {
    Query(MetricQuery),
    Composite(Composite),
}

impl Metric {
    pub(crate) fn parse(body: Value) -> Result<Self, serde_json::Error> {
        if Self::combines(&body) {
            return serde_json::from_value(body).map(Self::Composite);
        }

        serde_json::from_value(body).map(Self::Query)
    }

    pub(crate) fn combines(body: &Value) -> bool {
        body.get(COMBINE_KEY).is_some()
    }

    pub(crate) fn ranking(&self) -> Option<Ranking<'_>> {
        match self {
            Self::Query(query) => query.ranking(),
            Self::Composite(_) => None,
        }
    }

    pub(crate) fn orders_by_measure(&self) -> bool {
        match self {
            Self::Query(query) => query.orders_by_measure(),
            Self::Composite(composite) => composite.orders_by_measure(),
        }
    }

    pub(crate) fn column_names(&self, clocked: bool) -> Vec<String> {
        match self {
            Self::Query(query) => query.column_names(clocked),
            Self::Composite(composite) => composite.column_names(clocked),
        }
    }

    pub(crate) fn groups(&self) -> &[String] {
        match self {
            Self::Query(query) => query.groups(),
            Self::Composite(composite) => composite.groups(),
        }
    }

    pub(crate) fn imposed_limit(&self) -> Option<u32> {
        match self {
            Self::Query(query) => query.imposed_limit(),
            Self::Composite(composite) => composite.imposed_limit(),
        }
    }

    pub(crate) fn labels(&self) -> BTreeMap<String, FieldLabel> {
        match self {
            Self::Query(query) => query.labels(),
            Self::Composite(composite) => composite.labels(),
        }
    }

    pub(crate) fn answers_one_row_per_bucket(&self) -> bool {
        match self {
            Self::Query(query) => query.answers_one_row_per_bucket(),
            Self::Composite(composite) => composite.answers_one_row_per_bucket(),
        }
    }

    pub(crate) fn aggregates(&self, column: &str) -> bool {
        match self {
            Self::Query(query) => query.aggregates(column),
            Self::Composite(composite) => !composite.groups().iter().any(|key| key == column),
        }
    }

    pub(crate) fn names_a_limit(&self) -> bool {
        match self {
            Self::Query(query) => query.names_a_limit(),
            Self::Composite(composite) => composite.names_a_limit(),
        }
    }
}

#[cfg(test)]
mod tests;
