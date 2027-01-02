const MARK_PREFIX: &str = "insight-v3-core heal copy ";

/// Where a stopped heal left a scratch table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    /// The scratch table is a partial copy of the table: the copy continues.
    BeforeExchange,
    /// The scratch table is the old table: its missing rows go to the table.
    AfterExchange,
}

/// The `COMMENT` of a scratch table: the time it was made.
pub(super) fn mark(made_at_millis: i64) -> String {
    format!("{MARK_PREFIX}{made_at_millis}")
}

/// INVARIANT: an `EXCHANGE` moves the comment with the table. So the newer
/// mark is on the scratch table only before the exchange. A table that no
/// heal made has no mark, and is older than every scratch table.
pub(super) fn stage(scratch_comment: &str, table_comment: &str) -> Stage {
    if made_at(scratch_comment) > made_at(table_comment) {
        Stage::BeforeExchange
    } else {
        Stage::AfterExchange
    }
}

fn made_at(comment: &str) -> i64 {
    comment
        .strip_prefix(MARK_PREFIX)
        .and_then(|millis| millis.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newer_mark_tells_the_stage() {
        let cases = [
            (mark(2), mark(1), Stage::BeforeExchange),
            (mark(2), String::new(), Stage::BeforeExchange),
            (mark(1), mark(2), Stage::AfterExchange),
            (String::new(), mark(2), Stage::AfterExchange),
            (String::new(), String::new(), Stage::AfterExchange),
            (mark(2), mark(2), Stage::AfterExchange),
            (
                "a comment of an operator".to_owned(),
                String::new(),
                Stage::AfterExchange,
            ),
            (
                format!("{MARK_PREFIX}soon"),
                String::new(),
                Stage::AfterExchange,
            ),
        ];

        for (scratch, table, expected) in cases {
            assert_eq!(
                stage(&scratch, &table),
                expected,
                "scratch {scratch:?}, table {table:?}"
            );
        }
    }
}
