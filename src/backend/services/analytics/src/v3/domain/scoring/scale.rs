pub(crate) const WINSOR_LOW: u8 = 5;
pub(crate) const WINSOR_HIGH: u8 = 95;

pub(crate) struct Scale {
    low: f64,
    high: f64,
    sorted: Vec<f64>,
    pub(crate) median: f64,
}

impl Scale {
    pub(crate) fn new(values: &[f64], low_percent: u8, high_percent: u8) -> Option<Self> {
        if values.is_empty() {
            return None;
        }
        let mut raw = values.to_vec();
        raw.sort_by(f64::total_cmp);
        let median = median_of(&raw);
        let low = quantile(&raw, low_percent);
        let high = quantile(&raw, high_percent).max(low);
        let sorted: Vec<f64> = raw
            .into_iter()
            .map(|value| value.clamp(low, high))
            .collect();
        Some(Self {
            low,
            high,
            sorted,
            median,
        })
    }

    pub(crate) fn percentile(&self, raw: f64, higher_is_better: bool) -> f64 {
        let clipped = raw.clamp(self.low, self.high);
        let less = self.sorted.partition_point(|value| *value < clipped);
        let end = self.sorted.partition_point(|value| *value <= clipped);
        let equal = end.saturating_sub(less);
        let worse = if higher_is_better {
            less
        } else {
            self.sorted.len().saturating_sub(end)
        };
        let n = self.sorted.len();
        if n == 0 {
            return 0.0;
        }
        let rank = usize_as_f64(worse) + 0.5 * usize_as_f64(equal);
        rank / usize_as_f64(n) * 100.0
    }
}

pub(crate) fn median_of(sorted: &[f64]) -> f64 {
    let len = sorted.len();
    if len == 0 {
        return 0.0;
    }
    let mid = len / 2;
    if len % 2 == 1 {
        return sorted[mid];
    }
    f64::midpoint(sorted[mid - 1], sorted[mid])
}

pub(crate) fn quantile(sorted: &[f64], percent: u8) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let percent = usize::from(percent.min(100));
    let last = sorted.len() - 1;
    let product = last.saturating_mul(percent);
    let lo = (product / 100).min(last);
    let rem = product % 100;
    let hi = if rem == 0 { lo } else { lo + 1 }.min(last);
    let low = sorted.get(lo).copied().unwrap_or(0.0);
    let high = sorted.get(hi).copied().unwrap_or(low);
    let fraction = f64::from(u8::try_from(rem).unwrap_or(0));
    low + (high - low) * fraction / 100.0
}

pub(crate) fn floor_i32(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    let floored = value.floor();
    if floored > f64::from(i32::MAX) || floored < f64::from(i32::MIN) {
        return 0;
    }
    #[expect(clippy::cast_possible_truncation)]
    {
        floored as i32
    }
}

pub(crate) fn round_i32(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    let rounded = value.round();
    if rounded > f64::from(i32::MAX) || rounded < f64::from(i32::MIN) {
        return 0;
    }
    #[expect(clippy::cast_possible_truncation)]
    {
        rounded as i32
    }
}

fn usize_as_f64(value: usize) -> f64 {
    u32::try_from(value).map_or(f64::from(u32::MAX), f64::from)
}

#[cfg(test)]
mod bounds {
    use super::quantile;

    #[test]
    fn a_percent_past_100_stays_inside_the_sample() {
        let sorted = [1.0, 2.0, 3.0];
        assert_eq!(quantile(&sorted, 100).to_bits(), 3.0_f64.to_bits());
        assert_eq!(quantile(&sorted, 255).to_bits(), 3.0_f64.to_bits());
        assert_eq!(quantile(&[], 100).to_bits(), 0.0_f64.to_bits());
    }
}
