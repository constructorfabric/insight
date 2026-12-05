use chrono::{Days, NaiveDate};
use serde_json::Value;
use toolkit_canonical_errors::CanonicalError;
use uuid::Uuid;

use super::AppState;
use super::scoring::{RecalculateRequest, run_calculation_by};
use crate::domain::access::{Caller, PersonId};

pub(crate) const SYSTEM: &str = "system";

const WINDOW: Days = Days::new(90);

pub(crate) fn nightly_request(today: NaiveDate) -> RecalculateRequest {
    let from = today - WINDOW;
    RecalculateRequest {
        from: day(from),
        to: day(today),
        compare_from: Some(day(from - WINDOW)),
        compare_to: Some(day(from)),
        config_version: None,
        scoring_version: None,
        dry_run: false,
    }
}

pub(crate) async fn run_nightly(
    state: &AppState,
    today: NaiveDate,
) -> Result<Value, CanonicalError> {
    let system = Caller::administrator(PersonId::new(Uuid::nil()));
    run_calculation_by(state, system, SYSTEM, nightly_request(today)).await
}

fn day(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::nightly_request;

    fn day(raw: &str) -> NaiveDate {
        NaiveDate::parse_from_str(raw, "%Y-%m-%d").unwrap_or_else(|error| panic!("{raw}: {error}"))
    }

    #[test]
    fn the_nightly_window_is_90_full_days_against_the_90_before() {
        let request = nightly_request(day("2026-12-03"));

        assert_eq!(request.from, "2026-09-04");
        assert_eq!(request.to, "2026-12-03");
        assert_eq!(request.compare_from.as_deref(), Some("2026-06-06"));
        assert_eq!(request.compare_to.as_deref(), Some("2026-09-04"));
        assert_eq!(request.config_version, None);
        assert_eq!(request.scoring_version, None);
        assert!(!request.dry_run);
    }
}
