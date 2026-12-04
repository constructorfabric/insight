use std::num::NonZeroU32;

use serde::Deserialize;
use serde_json::Value;

use super::agg::Agg;
use super::field::{Field, ratio_sql};
use super::filter::FilterBind;
use super::over::Over;
use super::{
    Bound, ColumnKind, MetricQuery, MetricQueryError, ROWS_COLUMN, bound_by, column_kind,
    series_by_name,
};
use crate::domain::kinds::dataset::declaration::{BUCKET_COLUMN, Declaration};

const OTHER_LABEL: &str = "Other";
const MAX_LABEL_CHARS: usize = 64;
const TOTAL_COLUMN: &str = "__total";
const RANK_COLUMN: &str = "__rank";
const PLACE_COLUMN: &str = "__place";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Top {
    by: String,
    n: NonZeroU32,
    #[serde(default)]
    other: Rest,
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "Value")]
enum Rest {
    #[default]
    Dropped,
    Folded(String),
}

impl TryFrom<Value> for Rest {
    type Error = String;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        match value {
            Value::Null | Value::Bool(false) => Ok(Self::Dropped),
            Value::Bool(true) => Ok(Self::Folded(OTHER_LABEL.to_owned())),
            Value::String(label)
                if !label.trim().is_empty() && label.chars().count() <= MAX_LABEL_CHARS =>
            {
                Ok(Self::Folded(label))
            }
            _ => Err(format!(
                "`top.other` is true, false, or the name of the folded group in 1 to \
                 {MAX_LABEL_CHARS} characters"
            )),
        }
    }
}

impl Top {
    pub(super) fn by(&self) -> &str {
        &self.by
    }

    pub(super) fn folded_label(&self) -> Option<&str> {
        match &self.other {
            Rest::Dropped => None,
            Rest::Folded(label) => Some(label),
        }
    }
}

impl MetricQuery {
    pub(super) fn ranked_groups(&self) -> Result<(&str, Vec<&str>), MetricQueryError> {
        let groups: Vec<&str> = self
            .group_by
            .iter()
            .map(String::as_str)
            .filter(|group| *group != BUCKET_COLUMN)
            .collect();
        let Some((&ranked, series)) = groups.split_first() else {
            return Err(MetricQueryError::TopUngrouped);
        };

        Ok((ranked, series.to_vec()))
    }

    // INVARIANT: the name of the folded group is the first `?` of the text. The fold selects it
    // ahead of every value the grouped rows bind, and the fill binds its values after them.
    pub(super) fn ranked(
        &self,
        top: &Top,
        grouped: &str,
        bucketed: bool,
        filled: bool,
        over: Option<Over<'_>>,
        binds: &mut Vec<FilterBind>,
    ) -> Result<String, MetricQueryError> {
        let (ranked, series) = self.ranked_groups()?;
        let additive = self.fields.iter().any(|field| {
            field.as_name == top.by
                && field.divide.is_none()
                && field.agg.is_some_and(Agg::additive)
        });
        if !additive {
            return Err(MetricQueryError::TopBy(top.by.clone()));
        }

        let ranks = format!(
            "SELECT *, dense_rank() OVER (ORDER BY `{TOTAL_COLUMN}` DESC, `{ranked}` ASC) AS \
             `{RANK_COLUMN}` FROM (SELECT *, sum(`{}`) OVER (PARTITION BY `{ranked}`) AS \
             `{TOTAL_COLUMN}` FROM ({grouped}))",
            top.by
        );
        let n = top.n;

        match &top.other {
            Rest::Dropped => Ok(format!(
                "SELECT *, `{RANK_COLUMN}` AS `{PLACE_COLUMN}` FROM ({ranks}) \
                 WHERE `{RANK_COLUMN}` <= {n}"
            )),
            Rest::Folded(label) => {
                let fold = Fold {
                    ranked,
                    series: &series,
                    n,
                    bucketed,
                    filled,
                };
                let folded = self.folded(&fold, &ranks, over.map(|over| over.declaration))?;
                binds.insert(0, FilterBind::Str(label.clone()));

                Ok(folded)
            }
        }
    }

    // INVARIANT: the place, not the shown name, keeps a group apart, so a group named like the
    // folded group never merges with it.
    fn folded(
        &self,
        fold: &Fold<'_>,
        ranks: &str,
        declaration: Option<&Declaration>,
    ) -> Result<String, MetricQueryError> {
        let text = self
            .fields
            .iter()
            .find(|field| field.as_name == fold.ranked)
            .is_some_and(|field| column_kind(field, declaration) == ColumnKind::Text);
        if !text {
            return Err(MetricQueryError::TopOtherOfNonText(fold.ranked.to_owned()));
        }

        let n = fold.n;
        let bucket = fold.bucketed.then(|| format!("`{BUCKET_COLUMN}`"));
        let mut grouped: Vec<String> = bucket.iter().cloned().collect();
        let mut shown: Vec<String> = bucket.iter().cloned().collect();
        for field in &self.fields {
            let name = field.as_name.as_str();
            if let Some((numerator, denominator)) = field.divided()? {
                let ratio = ratio_sql(numerator, denominator, field.percent);
                shown.push(format!("{} AS `{name}`", field.in_whole_units(ratio)));
                continue;
            }

            grouped.push(if name == fold.ranked {
                format!("if(`{PLACE_COLUMN}` <= {n}, any(toString(`{name}`)), ?) AS `{name}`")
            } else if fold.series.contains(&name) {
                format!("`{name}`")
            } else {
                format!("{} AS `{name}`", folded(field)?)
            });
            shown.push(format!("`{name}`"));
        }
        grouped.push(format!("`{PLACE_COLUMN}`"));
        shown.push(format!("`{PLACE_COLUMN}`"));
        if fold.filled {
            grouped.push(format!("sum(`{ROWS_COLUMN}`) AS `{ROWS_COLUMN}`"));
            shown.push(format!("`{ROWS_COLUMN}`"));
        }

        let keys: Vec<String> = bucket
            .into_iter()
            .chain([format!("`{PLACE_COLUMN}`")])
            .chain(fold.series.iter().map(|name| format!("`{name}`")))
            .collect();
        let rest = n.get().saturating_add(1);

        Ok(format!(
            "SELECT {} FROM (SELECT {} FROM (SELECT *, least(`{RANK_COLUMN}`, {rest}) AS \
             `{PLACE_COLUMN}` FROM ({ranks})) GROUP BY {})",
            shown.join(", "),
            grouped.join(", "),
            keys.join(", ")
        ))
    }

    pub(super) fn top_series(&self) -> Result<Vec<String>, MetricQueryError> {
        let (ranked, series) = self.ranked_groups()?;
        let mut terms = vec![format!("`{PLACE_COLUMN}`"), format!("`{ranked}`")];
        terms.extend(series_by_name(&series));

        Ok(terms)
    }

    pub(super) fn top_bounded(
        &self,
        sql: &mut String,
        filled: bool,
        bucketed: bool,
        bound: Bound,
    ) -> Result<(), MetricQueryError> {
        let (_, series) = self.ranked_groups()?;
        let bucket = bucketed.then(|| format!("`{BUCKET_COLUMN}`"));
        if !filled {
            let columns: Vec<String> = bucket
                .iter()
                .cloned()
                .chain(
                    self.fields
                        .iter()
                        .map(|field| format!("`{}`", field.as_name)),
                )
                .collect();
            *sql = format!("SELECT {} FROM ({sql})", columns.join(", "));
        }

        let ordered = match bound {
            Bound::Whole => true,
            Bound::Paged => self.limit.is_some(),
            Bound::Subquery { .. } => false,
        };
        if ordered {
            let order: Vec<String> = self
                .order_by
                .iter()
                .filter(|order| bucketed || order.field != BUCKET_COLUMN)
                .map(|order| format!("`{}` {}", order.field, order.direction.sql()))
                .chain(bucket)
                .chain([format!("`{PLACE_COLUMN}`")])
                .chain(series.iter().map(|name| format!("`{name}`")))
                .collect();
            sql.push_str(" ORDER BY ");
            sql.push_str(&order.join(", "));
        }
        bound_by(sql, bound, self.row_limit(), None, &[], &[], false);

        Ok(())
    }
}

#[derive(Debug)]
struct Fold<'a> {
    ranked: &'a str,
    series: &'a [&'a str],
    n: NonZeroU32,
    bucketed: bool,
    filled: bool,
}

fn folded(field: &Field) -> Result<String, MetricQueryError> {
    let function = match field.agg {
        Some(Agg::Count | Agg::Sum) => "sum",
        Some(Agg::Min) => "min",
        Some(Agg::Max) => "max",
        Some(Agg::Avg | Agg::CountDistinct | Agg::Last | Agg::Percentile(_)) | None => {
            return Err(MetricQueryError::TopUnfolded(field.as_name.clone()));
        }
    };

    Ok(format!("{function}(`{}`)", field.as_name))
}

#[cfg(test)]
mod tests;
