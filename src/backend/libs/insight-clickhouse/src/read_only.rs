//! A replicated table that cannot take writes for now.

use crate::missing_relation::reported_code;

const TABLE_IS_READ_ONLY: u32 = 242;

/// The replica that received a write holds the table read-only, for example
/// while it sets up a table just created, or while it has no Keeper session.
/// The same write can succeed a moment later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the replica holds the table read-only for now")]
pub struct ReadOnlyReplica;

impl ReadOnlyReplica {
    #[must_use]
    pub fn from_error(error: &clickhouse::error::Error) -> Option<Self> {
        Self::from_message(&error.to_string())
    }

    #[must_use]
    pub fn from_message(message: &str) -> Option<Self> {
        (reported_code(message)? == TABLE_IS_READ_ONLY).then_some(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_read_only_table_is_reported_as_one() {
        let cases = [
            (
                "Code: 242. DB::Exception: Table is in readonly mode (replica path: /clickhouse/tables/t/01/replicas/ch2). (TABLE_IS_READ_ONLY)",
                true,
            ),
            (
                "Code: 242. DB::Exception: There was an error on [ch2:9000]: Code: 242. DB::Exception: Table is in readonly mode",
                true,
            ),
            ("Code: 60. DB::Exception: Unknown table", false),
            ("Code: 2420. DB::Exception: something else", false),
            ("Table is in readonly mode", false),
        ];

        for (message, read_only) in cases {
            assert_eq!(
                ReadOnlyReplica::from_message(message).is_some(),
                read_only,
                "{message}"
            );
        }
    }
}
