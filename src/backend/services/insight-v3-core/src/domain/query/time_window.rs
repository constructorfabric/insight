mod grain;
mod periods;

use chrono::{DateTime, Datelike as _, Days, Months, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub(crate) use grain::Grain;
pub(crate) use periods::Period;

const NAIVE_INSTANTS: [&str; 2] = ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"];

const PRESETS: [(&str, RequestedRange); 7] = [
    ("PDC", RequestedRange::PreviousDay),
    (
        "P7D",
        RequestedRange::RollingDays {
            days: 7,
            grain: Grain::Day,
        },
    ),
    (
        "P30D",
        RequestedRange::RollingDays {
            days: 30,
            grain: Grain::Day,
        },
    ),
    ("PMC", RequestedRange::PreviousMonth),
    ("PQC", RequestedRange::PreviousQuarter),
    (
        "P1Y",
        RequestedRange::RollingDays {
            days: 365,
            grain: Grain::Month,
        },
    ),
    ("inf", RequestedRange::AllTime),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Grid {
    pub(crate) from: DateTime<Utc>,
    pub(crate) to: DateTime<Utc>,
    pub(crate) grain: Grain,
    pub(crate) buckets: u32,
    pub(crate) rows_per_series: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Bounds {
    Unbounded,
    Finite {
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AskedRange(Bounds);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(from = "DecodedWindow")]
pub(crate) enum Window {
    Unwindowed,
    Requested {
        bounds: Bounds,
        grain: Option<Grain>,
        #[serde(skip_serializing)]
        asked: AskedRange,
    },
}

#[derive(Debug, Deserialize)]
enum DecodedWindow {
    Unwindowed,
    Requested {
        bounds: Bounds,
        grain: Option<Grain>,
    },
}

impl From<DecodedWindow> for Window {
    fn from(decoded: DecodedWindow) -> Self {
        match decoded {
            DecodedWindow::Unwindowed => Self::Unwindowed,
            // SAFETY: a drilldown cursor holds a window from the client. The maximum
            // of a decoded window applies to the bounds that it reads.
            DecodedWindow::Requested { bounds, grain } => Self::Requested {
                bounds,
                grain,
                asked: AskedRange(bounds),
            },
        }
    }
}

const EPOCH_INSTANT: Bounds = Bounds::Finite {
    from: DateTime::UNIX_EPOCH,
    to: DateTime::UNIX_EPOCH,
};

impl Window {
    pub(crate) const EMPTY: Self = Self::Requested {
        bounds: EPOCH_INSTANT,
        grain: Some(Grain::Day),
        asked: AskedRange(EPOCH_INSTANT),
    };

    pub(crate) fn legacy() -> Self {
        Self::Unwindowed
    }

    pub(crate) fn unbucketed(self) -> Self {
        match self {
            Self::Unwindowed => Self::Unwindowed,
            Self::Requested { bounds, asked, .. } => Self::Requested {
                bounds,
                grain: None,
                asked,
            },
        }
    }

    pub(crate) fn grained(self, pin: Option<Grain>) -> Self {
        match (self, pin) {
            (
                Self::Requested {
                    bounds,
                    grain: Some(_),
                    asked,
                },
                Some(pin),
            ) => Self::Requested {
                bounds,
                grain: Some(pin),
                asked,
            },
            (window, _) => window,
        }
    }

    pub(crate) fn grain(&self) -> Option<Grain> {
        match self {
            Self::Unwindowed => None,
            Self::Requested { grain, .. } => *grain,
        }
    }

    pub(crate) fn grid(&self) -> Result<Option<Grid>, WindowError> {
        let Self::Requested {
            bounds: Bounds::Finite { from, to },
            grain: Some(grain),
            ..
        } = *self
        else {
            return Ok(None);
        };

        let start = grain.start_of(from).ok_or(WindowError::Overflow)?;
        let partial = start != from;
        let first = if partial {
            grain.end(start).ok_or(WindowError::Overflow)?
        } else {
            from
        };
        let last_instant = DateTime::from_timestamp_millis(to.timestamp_millis().saturating_sub(1))
            .ok_or(WindowError::Overflow)?;
        let last = grain.start_of(last_instant).ok_or(WindowError::Overflow)?;
        let buckets = if last < first {
            0
        } else {
            u32::try_from(grain.steps(first, last).saturating_add(1))
                .map_err(|_| WindowError::Overflow)?
        };

        Ok(Some(Grid {
            from: first,
            to,
            grain,
            buckets,
            rows_per_series: buckets.saturating_add(u32::from(partial)),
        }))
    }

    pub(crate) fn label_of(&self, bucket: DateTime<Utc>) -> DateTime<Utc> {
        self.opening_day().map_or(bucket, |day| bucket.max(day))
    }

    fn opening_day(&self) -> Option<DateTime<Utc>> {
        let Self::Requested {
            bounds: Bounds::Finite { from, .. },
            grain: Some(_),
            ..
        } = *self
        else {
            return None;
        };

        Grain::Day.start_of(from)
    }

    pub(crate) fn within(self, start: DateTime<Utc>, end: DateTime<Utc>) -> Option<Self> {
        let Self::Requested { bounds, grain, .. } = self else {
            return Some(self);
        };
        let (from, to) = match bounds {
            Bounds::Unbounded => (start, end),
            Bounds::Finite { from, to } => (from.max(start), to.min(end)),
        };

        let narrowed = Bounds::Finite { from, to };

        // INVARIANT: the maximum applies to the bounds a narrowed window reads, as for a window that a cursor carries.
        (from < to).then_some(Self::Requested {
            bounds: narrowed,
            grain,
            asked: AskedRange(narrowed),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RequestedRange {
    PreviousDay,
    RollingDays { days: u64, grain: Grain },
    PreviousMonth,
    PreviousQuarter,
    AllTime,
    Interval { from: NaiveDate, to: NaiveDate },
}

impl RequestedRange {
    pub(crate) fn parse(value: &str) -> Result<Self, WindowError> {
        match PRESETS.iter().find(|(token, _)| *token == value) {
            Some((_, preset)) => Ok(*preset),
            None => Self::parse_interval(value),
        }
    }

    fn parse_interval(value: &str) -> Result<Self, WindowError> {
        let Some((from, to)) = value.split_once('/') else {
            return Err(WindowError::Range(value.to_owned()));
        };
        if to.contains('/') {
            return Err(WindowError::Range(value.to_owned()));
        }

        let from = canonical_date(from).ok_or_else(|| WindowError::Range(value.to_owned()))?;
        let to = canonical_date(to).ok_or_else(|| WindowError::Range(value.to_owned()))?;
        if from >= to {
            return Err(WindowError::Range(value.to_owned()));
        }

        Ok(Self::Interval { from, to })
    }

    pub(crate) fn resolve(&self, now: DateTime<Utc>) -> Result<Window, WindowError> {
        let bounds = self.bounds(now)?;

        Ok(Window::Requested {
            bounds,
            grain: Some(self.grain()),
            asked: AskedRange(bounds),
        })
    }

    fn resolve_previous(self, now: DateTime<Utc>) -> Result<Window, WindowError> {
        let asked = self.bounds(now)?;
        let Bounds::Finite { from, to } = asked else {
            return Err(WindowError::NoPreviousPeriod);
        };
        let earlier = match self {
            Self::PreviousMonth => from.checked_sub_months(Months::new(1)),
            Self::PreviousQuarter => from.checked_sub_months(Months::new(3)),
            Self::PreviousDay
            | Self::RollingDays { .. }
            | Self::AllTime
            | Self::Interval { .. } => from.checked_sub_signed(to.signed_duration_since(from)),
        }
        .ok_or(WindowError::Overflow)?;

        Ok(Window::Requested {
            bounds: Bounds::Finite {
                from: earlier,
                to: from,
            },
            grain: Some(self.grain()),
            asked: AskedRange(asked),
        })
    }

    fn bounds(&self, now: DateTime<Utc>) -> Result<Bounds, WindowError> {
        if *self == Self::AllTime {
            return Ok(Bounds::Unbounded);
        }

        if let Self::Interval { from, to } = self {
            return Ok(Bounds::Finite {
                from: midnight(*from)?,
                to: midnight(*to)?,
            });
        }

        let local_now = now.naive_utc();
        let (from, to) = match *self {
            Self::PreviousDay => {
                let to = local_now.date();
                let from = to
                    .checked_sub_days(Days::new(1))
                    .ok_or(WindowError::Overflow)?;
                (midnight(from)?, midnight(to)?)
            }
            Self::RollingDays { days, .. } => {
                let from_naive = local_now
                    .checked_sub_days(Days::new(days))
                    .ok_or(WindowError::Overflow)?;
                (from_naive.and_utc(), now)
            }
            Self::PreviousMonth => {
                let this_month = NaiveDate::from_ymd_opt(local_now.year(), local_now.month(), 1)
                    .ok_or(WindowError::Overflow)?;
                let previous = this_month
                    .checked_sub_months(Months::new(1))
                    .ok_or(WindowError::Overflow)?;
                (midnight(previous)?, midnight(this_month)?)
            }
            Self::PreviousQuarter => {
                let quarter_month = ((local_now.month() - 1) / 3) * 3 + 1;
                let this_quarter = NaiveDate::from_ymd_opt(local_now.year(), quarter_month, 1)
                    .ok_or(WindowError::Overflow)?;
                let previous = this_quarter
                    .checked_sub_months(Months::new(3))
                    .ok_or(WindowError::Overflow)?;
                (midnight(previous)?, midnight(this_quarter)?)
            }
            Self::AllTime | Self::Interval { .. } => return Ok(Bounds::Unbounded),
        };

        Ok(Bounds::Finite { from, to })
    }

    fn grain(self) -> Grain {
        match self {
            Self::PreviousDay => Grain::Hour,
            Self::RollingDays { grain, .. } => grain,
            Self::PreviousMonth => Grain::Day,
            Self::PreviousQuarter => Grain::Week,
            Self::AllTime => Grain::Month,
            Self::Interval { from, to } => grain_for_days((to - from).num_days()),
        }
    }
}

pub(crate) fn canonical_date(value: &str) -> Option<NaiveDate> {
    if value.len() != 10 {
        return None;
    }
    let parsed = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
    (parsed.format("%Y-%m-%d").to_string() == value).then_some(parsed)
}

pub(crate) fn moment(text: &str) -> Option<DateTime<Utc>> {
    if let Ok(moment) = DateTime::parse_from_rfc3339(text) {
        return Some(moment.to_utc());
    }
    if let Some(naive) = NAIVE_INSTANTS
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
    {
        return Some(naive.and_utc());
    }

    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|day| day.and_hms_opt(0, 0, 0))
        .map(|midnight| midnight.and_utc())
}

fn grain_for_days(days: i64) -> Grain {
    match days {
        1 => Grain::Hour,
        2..=31 => Grain::Day,
        32..=92 => Grain::Week,
        _ => Grain::Month,
    }
}

fn midnight(date: NaiveDate) -> Result<DateTime<Utc>, WindowError> {
    Ok(date
        .and_hms_opt(0, 0, 0)
        .ok_or(WindowError::Overflow)?
        .and_utc())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WindowRequest {
    range: Option<RequestedRange>,
    bucketed: bool,
    previous: bool,
}

impl WindowRequest {
    pub(crate) fn parse(range: Option<&str>, bucketed: Option<bool>) -> Result<Self, WindowError> {
        Ok(Self {
            range: range.map(RequestedRange::parse).transpose()?,
            bucketed: bucketed.unwrap_or(true),
            previous: false,
        })
    }

    pub(crate) fn previous(self) -> Result<Self, WindowError> {
        match self.range {
            None | Some(RequestedRange::AllTime) => Err(WindowError::NoPreviousPeriod),
            Some(_) => Ok(Self {
                previous: true,
                ..self
            }),
        }
    }

    pub(crate) fn is_ranged(&self) -> bool {
        self.range.is_some()
    }

    pub(crate) fn resolve(&self, now: DateTime<Utc>) -> Result<Window, WindowError> {
        let Some(range) = self.range else {
            return Ok(Window::legacy());
        };

        let window = if self.previous {
            range.resolve_previous(now)?
        } else {
            range.resolve(now)?
        };

        Ok(if self.bucketed {
            window
        } else {
            window.unbucketed()
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MaximumRange {
    Days(u32),
    Months(u32),
    Years(u32),
}

impl MaximumRange {
    pub(crate) fn parse(value: &str) -> Result<Self, WindowError> {
        let Some(body) = value.strip_prefix('P') else {
            return Err(WindowError::Maximum(value.to_owned()));
        };
        let Some((digits, unit)) = body.split_at_checked(body.len().saturating_sub(1)) else {
            return Err(WindowError::Maximum(value.to_owned()));
        };
        let amount = digits
            .parse::<u32>()
            .ok()
            .filter(|amount| *amount > 0)
            .ok_or_else(|| WindowError::Maximum(value.to_owned()))?;

        match unit {
            "D" => Ok(Self::Days(amount)),
            "M" => Ok(Self::Months(amount)),
            "Y" => Ok(Self::Years(amount)),
            _ => Err(WindowError::Maximum(value.to_owned())),
        }
    }

    pub(crate) fn allows(self, asked: AskedRange) -> bool {
        let AskedRange(Bounds::Finite { from, to }) = asked else {
            return false;
        };

        let from = from.date_naive();
        let to = to.date_naive();
        let earliest = match self {
            Self::Days(days) => to.checked_sub_days(Days::new(u64::from(days))),
            Self::Months(months) => to.checked_sub_months(Months::new(months)),
            Self::Years(years) => years
                .checked_mul(12)
                .and_then(|months| to.checked_sub_months(Months::new(months))),
        };

        earliest.is_some_and(|earliest| from >= earliest)
    }
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub(crate) enum WindowError {
    #[error("unsupported or malformed time range `{0}`")]
    Range(String),
    #[error("maximum range `{0}` must be a positive day, month or year duration")]
    Maximum(String),
    #[error("time range arithmetic overflowed")]
    Overflow,
    #[error(
        "a previous period needs a bounded range; this run names no range, or the unbounded `inf`"
    )]
    NoPreviousPeriod,
}

#[cfg(test)]
mod tests;
