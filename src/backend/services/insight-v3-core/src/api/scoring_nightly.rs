use chrono::{Days, NaiveDate};
use serde_json::Value;
use toolkit_canonical_errors::CanonicalError;
use uuid::Uuid;

use super::AppState;
use super::scoring::run_calculation_on;
use crate::domain::access::{Caller, PersonId};

pub(crate) const SYSTEM: &str = "system";

#[derive(Debug)]
pub(crate) struct ScoringWindow {
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) compare_from: String,
    pub(crate) compare_to: String,
}

pub(crate) fn scoring_window(today: NaiveDate, days: u32) -> ScoringWindow {
    let window = Days::new(u64::from(days));
    let from = today - window;
    ScoringWindow {
        from: day(from),
        to: day(today),
        compare_from: day(from - window),
        compare_to: day(from),
    }
}

pub(crate) async fn run_nightly(
    state: &AppState,
    today: NaiveDate,
) -> Result<Value, CanonicalError> {
    let Some(tenant) = state.install_tenant() else {
        tracing::error!("nightly scoring needs the install tenant; the installation names none");
        return Err(CanonicalError::internal("the installation names no tenant").create());
    };
    // Nightly scoring runs for the install tenant until it runs per tenant (#4598).
    let system = Caller::administrator(PersonId::new(Uuid::nil()), tenant);
    run_calculation_on(state, system, SYSTEM, today).await
}

fn day(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::scoring_window;

    fn day(raw: &str) -> NaiveDate {
        NaiveDate::parse_from_str(raw, "%Y-%m-%d").unwrap_or_else(|error| panic!("{raw}: {error}"))
    }

    #[test]
    fn the_nightly_window_is_90_full_days_against_the_90_before() {
        let window = scoring_window(day("2026-12-03"), 90);

        assert_eq!(window.from, "2026-09-04");
        assert_eq!(window.to, "2026-12-03");
        assert_eq!(window.compare_from, "2026-06-06");
        assert_eq!(window.compare_to, "2026-09-04");
    }

    #[test]
    fn a_30_day_setting_gives_a_30_day_window_against_the_30_before() {
        let window = scoring_window(day("2026-12-03"), 30);

        assert_eq!(window.from, "2026-11-03");
        assert_eq!(window.to, "2026-12-03");
        assert_eq!(window.compare_from, "2026-10-04");
        assert_eq!(window.compare_to, "2026-11-03");
    }
}
