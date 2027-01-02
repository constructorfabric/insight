use std::ops::Range;

const HOUR_SECS: u32 = 3600;

/// Joins consecutive hours, given as `(start, rows)` in ascending order, into
/// ranges of `received_at` seconds that hold at most `max_rows` rows each. An
/// hour that holds more rows than `max_rows` is a range of its own.
pub(super) fn ranges(hours: &[(u32, u64)], max_rows: u64) -> Vec<Range<u32>> {
    let mut found: Vec<Range<u32>> = Vec::new();
    let mut rows_in_last = 0;

    for &(hour, rows) in hours {
        let end = hour.saturating_add(HOUR_SECS);
        match found.last_mut() {
            Some(last) if rows_in_last + rows <= max_rows => {
                last.end = end;
                rows_in_last += rows;
            }
            _ => {
                found.push(hour..end);
                rows_in_last = rows;
            }
        }
    }

    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const H0: u32 = 1_700_000_000 / HOUR_SECS * HOUR_SECS;
    const H1: u32 = H0 + HOUR_SECS;
    const H2: u32 = H1 + HOUR_SECS;
    const H9: u32 = H0 + 9 * HOUR_SECS;

    type Hours = &'static [(u32, u64)];
    type Spans = &'static [(u32, u32)];

    #[test]
    fn hours_join_into_ranges_under_the_row_limit() {
        let cases: [(Hours, u64, Spans); 6] = [
            (&[], 10, &[]),
            (&[(H0, 4)], 10, &[(H0, H1)]),
            (&[(H0, 4), (H1, 6)], 10, &[(H0, H2)]),
            (&[(H0, 4), (H1, 7)], 10, &[(H0, H1), (H1, H2)]),
            (&[(H0, 25), (H1, 1)], 10, &[(H0, H1), (H1, H2)]),
            (&[(H0, 1), (H9, 1)], 10, &[(H0, H9 + HOUR_SECS)]),
        ];

        for (hours, max_rows, expected) in cases {
            let found: Vec<(u32, u32)> = ranges(hours, max_rows)
                .into_iter()
                .map(|range| (range.start, range.end))
                .collect();
            assert_eq!(found, expected, "hours {hours:?}, at most {max_rows} rows");
        }
    }

    #[test]
    fn every_hour_falls_in_exactly_one_range() {
        let hours: Vec<(u32, u64)> = (0..50)
            .map(|n| (H0 + n * HOUR_SECS, u64::from(n % 7)))
            .collect();

        let found = ranges(&hours, 9);

        for (hour, _) in &hours {
            let holding = found.iter().filter(|range| range.contains(hour)).count();
            assert_eq!(holding, 1, "hour {hour} is in {holding} ranges");
        }
    }
}
