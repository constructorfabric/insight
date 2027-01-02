/// A relation a statement named and the warehouse does not have.
///
/// `ClickHouse` reports it inside the message rather than as a variant:
/// `UNKNOWN_TABLE` (60) for an absent table, `UNKNOWN_DATABASE` (81) for an
/// install whose database no creator has made yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the warehouse has no such relation")]
pub struct MissingRelation;

const UNKNOWN_TABLE: u32 = 60;
const UNKNOWN_DATABASE: u32 = 81;
const ABSENT_RELATION_CODES: [u32; 2] = [UNKNOWN_TABLE, UNKNOWN_DATABASE];
const CODE_MARKER: &str = "Code: ";

impl MissingRelation {
    #[must_use]
    pub fn from_error(error: &clickhouse::error::Error) -> Option<Self> {
        Self::from_message(&error.to_string())
    }

    #[must_use]
    pub fn from_message(message: &str) -> Option<Self> {
        let reported = reported_code(message)?;

        ABSENT_RELATION_CODES.contains(&reported).then_some(Self)
    }
}

pub(crate) fn reported_code(message: &str) -> Option<u32> {
    let (digits, after_digits) = first_code_digits(message)?;
    if !ends_at_code_boundary(after_digits) {
        return None;
    }

    digits.parse().ok()
}

fn first_code_digits(message: &str) -> Option<(&str, &str)> {
    let at = message.find(CODE_MARKER)? + CODE_MARKER.len();
    let after_marker = &message[at..];
    let digits_end = after_marker
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(after_marker.len());
    let (digits, after_digits) = after_marker.split_at(digits_end);

    (!digits.is_empty()).then_some((digits, after_digits))
}

fn ends_at_code_boundary(after_digits: &str) -> bool {
    let rest = after_digits.trim_end();
    rest.is_empty() || rest.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absent_table_or_database_reads_as_nothing_here_yet() {
        for message in [
            "bad response: Code: 60. DB::Exception: Table identity.x does not exist. (UNKNOWN_TABLE)",
            "Code: 81. DB::Exception: Database identity does not exist. (UNKNOWN_DATABASE)",
        ] {
            assert_eq!(
                MissingRelation::from_message(message),
                Some(MissingRelation),
                "should read as a missing relation: {message}"
            );
        }
    }

    /// A reply carrying its exception in `X-ClickHouse-Exception-Code` with an
    /// empty body leaves the code and nothing else, so the detection cannot
    /// depend on the wording around it.
    #[test]
    fn a_header_only_reply_reads_as_a_missing_relation_too() {
        for message in ["Code: 60", "bad response: Code: 81", "Code: 60\n"] {
            assert_eq!(
                MissingRelation::from_message(message),
                Some(MissingRelation),
                "should read as a missing relation: {message:?}"
            );
        }
    }

    #[test]
    fn a_failure_that_only_quotes_a_missing_relation_still_surfaces() {
        for message in [
            "bad response: Code: 279. DB::Exception: All connection tries failed: \
             Code: 60. DB::Exception: Table silver.x does not exist. (UNKNOWN_TABLE)",
            "Code: 241. DB::Exception: Memory limit exceeded while reading (UNKNOWN_TABLE)",
            "Code: 395. DB::Exception: Received from replica: UNKNOWN_DATABASE",
        ] {
            assert_eq!(
                MissingRelation::from_message(message),
                None,
                "a real failure must surface even when it names a relation: {message}"
            );
        }
    }

    #[test]
    fn a_real_failure_surfaces() {
        for message in [
            "Code: 241. DB::Exception: Memory limit (for query) exceeded",
            "bad response: Code: 999. DB::Exception: novel",
            "connection closed",
            "500 Internal Server Error",
        ] {
            assert_eq!(
                MissingRelation::from_message(message),
                None,
                "should surface: {message}"
            );
        }
    }

    #[test]
    fn a_longer_code_sharing_the_prefix_is_not_a_missing_relation() {
        for message in ["Code: 600. x", "Code: 810. y", "Code: 60 no period"] {
            assert_eq!(
                MissingRelation::from_message(message),
                None,
                "should surface: {message}"
            );
        }
    }

    #[test]
    fn the_classification_reads_the_error_as_a_caller_holds_it() {
        let absent = clickhouse::error::Error::BadResponse(
            "Code: 60. DB::Exception: Table identity.x does not exist. (UNKNOWN_TABLE)".to_owned(),
        );
        let real = clickhouse::error::Error::BadResponse(
            "Code: 241. DB::Exception: Memory limit exceeded".to_owned(),
        );

        assert_eq!(MissingRelation::from_error(&absent), Some(MissingRelation));
        assert_eq!(MissingRelation::from_error(&real), None);
    }
}
