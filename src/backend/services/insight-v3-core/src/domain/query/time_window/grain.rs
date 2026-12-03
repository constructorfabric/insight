use chrono::{
    DateTime, Datelike as _, Days, Months, NaiveTime, TimeDelta, Timelike as _, Utc, Weekday,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Grain {
    Hour,
    Day,
    Week,
    Month,
}

impl Grain {
    pub(crate) fn starts(self, instant: DateTime<Utc>) -> bool {
        let time = instant.time();
        let hour = time.minute() == 0 && time.second() == 0 && time.nanosecond() == 0;
        let day = hour && time.hour() == 0;

        match self {
            Self::Hour => hour,
            Self::Day => day,
            Self::Week => day && instant.weekday() == Weekday::Mon,
            Self::Month => day && instant.day() == 1,
        }
    }

    // INVARIANT: this is the bucket that bucket_expression in metric_query/clock.rs gives the instant.
    pub(super) fn start_of(self, instant: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let day = instant.date_naive();
        let start = match self {
            Self::Hour => day.and_hms_opt(instant.hour(), 0, 0)?,
            Self::Day => day.and_time(NaiveTime::MIN),
            Self::Week => {
                let since_monday = Days::new(u64::from(day.weekday().num_days_from_monday()));
                day.checked_sub_days(since_monday)?.and_time(NaiveTime::MIN)
            }
            Self::Month => day.with_day(1)?.and_time(NaiveTime::MIN),
        };

        Some(start.and_utc())
    }

    pub(crate) fn end(self, start: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match self {
            Self::Hour => start.checked_add_signed(TimeDelta::hours(1)),
            Self::Day => start.checked_add_days(Days::new(1)),
            Self::Week => start.checked_add_days(Days::new(7)),
            Self::Month => start.checked_add_months(Months::new(1)),
        }
    }

    pub(super) fn steps(self, first: DateTime<Utc>, last: DateTime<Utc>) -> i64 {
        match self {
            Self::Hour => (last - first).num_hours(),
            Self::Day => (last - first).num_days(),
            Self::Week => (last - first).num_days() / 7,
            Self::Month => {
                let months = |instant: DateTime<Utc>| {
                    i64::from(instant.year()) * 12 + i64::from(instant.month0())
                };
                months(last) - months(first)
            }
        }
    }

    pub(super) fn back(self, start: DateTime<Utc>, count: u32) -> Option<DateTime<Utc>> {
        match self {
            Self::Hour => start.checked_sub_signed(TimeDelta::hours(i64::from(count))),
            Self::Day => start.checked_sub_days(Days::new(u64::from(count))),
            Self::Week => start.checked_sub_days(Days::new(7 * u64::from(count))),
            Self::Month => start.checked_sub_months(Months::new(count)),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }
}
