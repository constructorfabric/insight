use std::collections::HashMap;

use chrono::{DateTime, Utc};

use super::{Bounds, Window};

const MAX_PERIODS: u32 = 2_000;

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Period {
    pub(crate) start: DateTime<Utc>,
    pub(crate) end: DateTime<Utc>,
    pub(crate) complete: bool,
    pub(crate) rows: Vec<usize>,
}

impl Period {
    pub(crate) fn row(&self) -> Option<usize> {
        self.rows.first().copied()
    }
}

impl Window {
    pub(crate) fn periods(
        &self,
        now: DateTime<Utc>,
        buckets: &[Option<DateTime<Utc>>],
    ) -> Option<Vec<Period>> {
        let Self::Requested {
            bounds,
            grain: Some(grain),
            ..
        } = *self
        else {
            return None;
        };

        let mut rows_of: HashMap<DateTime<Utc>, Vec<usize>> = HashMap::new();
        for (row, bucket) in buckets.iter().enumerate() {
            if let Some(start) = bucket {
                rows_of.entry(*start).or_default().push(row);
            }
        }

        let (from, to) = match bounds {
            Bounds::Finite { from, to } => (Some(from), to),
            Bounds::Unbounded => (None, now),
        };
        let Some(opening) = from.or_else(|| rows_of.keys().min().copied()) else {
            return Some(Vec::new());
        };
        let completed_by = to.min(now);
        let ending = grain.start_of(to)?;
        let last = if ending < to {
            ending
        } else {
            grain.back(ending, 1)?
        };
        let earliest = grain.back(last, MAX_PERIODS - 1)?;

        let mut periods = Vec::new();
        let mut start = grain.start_of(opening)?.max(earliest);
        while start < to {
            let end = grain.end(start)?;
            periods.push(Period {
                start,
                end,
                complete: from.is_none_or(|from| from <= start) && end <= completed_by,
                rows: rows_of.remove(&start).unwrap_or_default(),
            });
            start = end;
        }

        Some(periods)
    }
}

#[cfg(test)]
mod tests;
