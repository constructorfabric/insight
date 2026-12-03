use chrono::{DateTime, Datelike as _, Days, Months, TimeDelta, Timelike as _, Utc, Weekday};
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

    pub(crate) fn end(self, start: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match self {
            Self::Hour => start.checked_add_signed(TimeDelta::hours(1)),
            Self::Day => start.checked_add_days(Days::new(1)),
            Self::Week => start.checked_add_days(Days::new(7)),
            Self::Month => start.checked_add_months(Months::new(1)),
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
