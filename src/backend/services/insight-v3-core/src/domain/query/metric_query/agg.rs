use std::fmt;

use serde::{Deserialize, Deserializer, de};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Agg {
    Count,
    CountDistinct,
    Sum,
    Avg,
    Min,
    Max,
    Percentile(Level),
}

impl Agg {
    pub(super) fn arithmetic(self) -> bool {
        match self {
            Self::Sum | Self::Avg | Self::Percentile(_) => true,
            Self::Count | Self::CountDistinct | Self::Min | Self::Max => false,
        }
    }

    pub(super) fn zero_without_rows(self) -> bool {
        match self {
            Self::Count | Self::CountDistinct | Self::Sum => true,
            Self::Avg | Self::Min | Self::Max | Self::Percentile(_) => false,
        }
    }

    pub(super) fn additive(self) -> bool {
        match self {
            Self::Count | Self::Sum => true,
            Self::CountDistinct | Self::Avg | Self::Min | Self::Max | Self::Percentile(_) => false,
        }
    }

    pub(crate) fn level(self) -> Option<f64> {
        match self {
            Self::Percentile(level) => Some(level.0),
            Self::Count | Self::CountDistinct | Self::Sum | Self::Avg | Self::Min | Self::Max => {
                None
            }
        }
    }

    pub(super) fn call(self, read: &str, condition: Option<&str>) -> String {
        // WORKAROUND: an exact quantile of no row is a number, not a null.
        // `OrNull` gives a null in its place, as `avg` does.
        let (function, combinator, level) = match self {
            Self::Count => ("count", "", String::new()),
            Self::CountDistinct => ("uniqExact", "", String::new()),
            Self::Sum => ("sum", "", String::new()),
            Self::Avg => ("avg", "", String::new()),
            Self::Min => ("min", "", String::new()),
            Self::Max => ("max", "", String::new()),
            Self::Percentile(level) => ("quantileExactInclusive", "OrNull", format!("({level})")),
        };

        match condition {
            Some(condition) => format!("{function}If{combinator}{level}({read}, {condition})"),
            None => format!("{function}{combinator}{level}({read})"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Level(f64);

impl fmt::Display for Level {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum AggName {
    Count,
    #[serde(rename = "count_distinct")]
    CountDistinct,
    Sum,
    Avg,
    Min,
    Max,
    Percentile,
}

#[derive(Debug, Deserialize)]
struct RawAggregation {
    #[serde(default)]
    agg: Option<AggName>,
    #[serde(default)]
    p: Option<f64>,
}

pub(super) fn aggregation<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Agg>, D::Error> {
    let RawAggregation { agg, p } = RawAggregation::deserialize(deserializer)?;

    Ok(match (agg, p) {
        (None, None) => None,
        (Some(AggName::Count), None) => Some(Agg::Count),
        (Some(AggName::CountDistinct), None) => Some(Agg::CountDistinct),
        (Some(AggName::Sum), None) => Some(Agg::Sum),
        (Some(AggName::Avg), None) => Some(Agg::Avg),
        (Some(AggName::Min), None) => Some(Agg::Min),
        (Some(AggName::Max), None) => Some(Agg::Max),
        (Some(AggName::Percentile), Some(p)) if p > 0.0 && p < 1.0 => {
            Some(Agg::Percentile(Level(p)))
        }
        (Some(AggName::Percentile), Some(p)) => {
            return Err(de::Error::custom(format!(
                "`p` of a percentile must be more than 0 and less than 1, such as 0.85; it is {p}"
            )));
        }
        (Some(AggName::Percentile), None) => {
            return Err(de::Error::custom(
                "`agg: percentile` needs `p`, its level: more than 0 and less than 1, such as 0.85",
            ));
        }
        (
            None
            | Some(
                AggName::Count
                | AggName::CountDistinct
                | AggName::Sum
                | AggName::Avg
                | AggName::Min
                | AggName::Max,
            ),
            Some(_),
        ) => {
            return Err(de::Error::custom(
                "`p` is the level of `agg: percentile`, and no other aggregate takes it",
            ));
        }
    })
}
