use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{Direction, FactorSource, InputPerson, ScoringConfig};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Report {
    #[serde(default = "default_scoring_version")]
    pub(crate) scoring_version: String,
    pub(crate) show_ranks: bool,
    pub(crate) normalization: String,
    #[serde(default)]
    pub(crate) winsor_low: Option<u8>,
    #[serde(default)]
    pub(crate) winsor_high: Option<u8>,
    pub(crate) scored: u32,
    pub(crate) median: Option<i32>,
    pub(crate) bands: Vec<super::Band>,
    pub(crate) pillars: Vec<PillarHead>,
    pub(crate) people: Vec<PersonReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PillarHead {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) weight: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PersonReport {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) scored: bool,
    #[serde(default)]
    pub(crate) scored_before: bool,
    pub(crate) score: Option<i32>,
    pub(crate) band_id: Option<String>,
    pub(crate) band_label: Option<String>,
    pub(crate) rank: Option<u32>,
    pub(crate) pillars: Vec<PillarScore>,
    pub(crate) change: Option<Change>,
    pub(crate) ahead: Option<Ahead>,
    pub(crate) context: Vec<ContextValue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PillarScore {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) weight: u16,
    pub(crate) points: i32,
    pub(crate) level: i32,
    pub(crate) band_id: String,
    pub(crate) band_label: String,
    pub(crate) factors: Vec<FactorScore>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FactorScore {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) unit: Option<String>,
    pub(crate) raw: f64,
    pub(crate) percentile: f64,
    pub(crate) median: f64,
    #[serde(default)]
    pub(crate) weight: Option<u16>,
    #[serde(default)]
    pub(crate) direction: Option<Direction>,
    #[serde(default)]
    pub(crate) source: Option<FactorSource>,
}

fn default_scoring_version() -> String {
    super::UNLABELLED_SCORING_VERSION.to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Change {
    pub(crate) was: i32,
    pub(crate) now: i32,
    pub(crate) total: i32,
    pub(crate) from_you: Option<i32>,
    pub(crate) from_team: Option<i32>,
    pub(crate) pillars: Vec<PillarDelta>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PillarDelta {
    pub(crate) id: String,
    pub(crate) was: i32,
    pub(crate) now: i32,
    pub(crate) delta: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Ahead {
    pub(crate) person_id: String,
    pub(crate) name: String,
    pub(crate) rank: u32,
    pub(crate) gap: i32,
    pub(crate) pillar_id: String,
    pub(crate) pillar_label: String,
    pub(crate) factor_id: Option<String>,
    pub(crate) factor_label: Option<String>,
    pub(crate) unit: Option<String>,
    pub(crate) you: Option<f64>,
    pub(crate) them: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ContextValue {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) description: String,
    pub(crate) format: String,
    pub(crate) value: Option<f64>,
}

struct Scale {
    low: f64,
    high: f64,
    sorted: Vec<f64>,
    median: f64,
}

struct Scored {
    score: i32,
    pillars: Vec<PillarScore>,
}

pub(crate) fn empty_reason(config: &ScoringConfig, people: &[InputPerson]) -> String {
    if people.is_empty() {
        return "the roster is empty".to_owned();
    }
    let active = stabilize(config, people);
    let quiet: Vec<&str> = config
        .pillars
        .iter()
        .filter(|pillar| {
            !pillar
                .factors
                .iter()
                .any(|factor| active.contains(&factor.id))
        })
        .map(|pillar| pillar.label.as_str())
        .collect();
    if !quiet.is_empty() {
        return format!("these pillars have no active factor: {}", quiet.join(", "));
    }
    "nobody has enough factors to score".to_owned()
}

pub(crate) fn fill_sources(report: &mut Report, config: &ScoringConfig) {
    let sources: HashMap<&str, &FactorSource> = config
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.factors)
        .map(|factor| (factor.id.as_str(), &factor.source))
        .collect();

    for person in &mut report.people {
        for pillar in &mut person.pillars {
            for factor in &mut pillar.factors {
                if factor.source.is_none() {
                    factor.source = sources
                        .get(factor.id.as_str())
                        .map(|source| (*source).clone());
                }
            }
        }
    }
}

/// Rank, median, and the person ahead are recomputed over the people this caller can see.
/// The stored score stays the org-relative number. The change split uses the people scored in
/// either window, so it stays when all of them are visible. One hidden unscored row does not clear it.
pub(crate) fn view_for(report: &Report, visible: &HashSet<String>) -> Report {
    let scored_are_visible = report
        .people
        .iter()
        .filter(|person| person.scored || person.scored_before)
        .all(|person| visible.contains(&person.id));
    let mut people: Vec<PersonReport> = report
        .people
        .iter()
        .filter(|person| visible.contains(&person.id))
        .cloned()
        .collect();
    for person in &mut people {
        person.rank = None;
        person.ahead = None;
        if !scored_are_visible && let Some(change) = person.change.as_mut() {
            change.from_you = None;
            change.from_team = None;
        }
    }
    let medians = factor_medians(&people);
    for person in &mut people {
        for pillar in &mut person.pillars {
            for factor in &mut pillar.factors {
                if let Some(median) = medians.get(&factor.id) {
                    factor.median = *median;
                }
            }
        }
    }
    assign_ranks(&mut people);
    Report {
        scored: count_scored(&people),
        median: median_score(&people),
        people,
        ..report.clone()
    }
}

fn factor_medians(people: &[PersonReport]) -> HashMap<String, f64> {
    let mut raws: HashMap<String, Vec<f64>> = HashMap::new();
    for person in people {
        for pillar in &person.pillars {
            for factor in &pillar.factors {
                raws.entry(factor.id.clone()).or_default().push(factor.raw);
            }
        }
    }
    raws.into_iter()
        .map(|(id, mut values)| {
            values.sort_by(f64::total_cmp);
            (id, median_of(&values))
        })
        .collect()
}

pub(crate) fn score(config: &ScoringConfig, now: &[InputPerson], prior: &[InputPerson]) -> Report {
    let current = prepare(config, now);
    let earlier = prepare(config, prior);
    let prior_people = prior_by_id(prior);
    let mut people = Vec::with_capacity(now.len());
    for person in now {
        let body = current
            .eligible
            .contains(person.id.as_str())
            .then(|| score_person(config, &person.factors, &current.scales))
            .flatten();
        let (scored, score_value, band_id, band_label, pillars) = match &body {
            Some(body) => (
                true,
                Some(body.score),
                band_of(&config.bands, body.score).map(|band| band.id.clone()),
                band_of(&config.bands, body.score).map(|band| band.label.clone()),
                body.pillars.clone(),
            ),
            None => (false, None, None, None, Vec::new()),
        };
        let change = change_of(
            config,
            person,
            body.as_ref(),
            prior_people.get(person.id.as_str()).copied(),
            &current.scales,
            &earlier.scales,
        );
        people.push(PersonReport {
            id: person.id.clone(),
            name: person.name.clone(),
            scored,
            scored_before: earlier.eligible.contains(person.id.as_str()),
            score: score_value,
            band_id,
            band_label,
            rank: None,
            pillars,
            change,
            ahead: None,
            context: context_of(config, person),
        });
    }
    assign_ranks(&mut people);
    Report {
        scoring_version: config.label().to_owned(),
        show_ranks: config.show_ranks,
        normalization: "org_relative".to_owned(),
        winsor_low: Some(config.winsor_low),
        winsor_high: Some(config.winsor_high),
        scored: count_scored(&people),
        median: median_score(&people),
        bands: config.bands.clone(),
        pillars: config
            .pillars
            .iter()
            .map(|pillar| PillarHead {
                id: pillar.id.clone(),
                label: pillar.label.clone(),
                weight: pillar.weight,
            })
            .collect(),
        people,
    }
}

struct Prepared {
    eligible: HashSet<String>,
    scales: HashMap<String, Scale>,
}

fn prepare(config: &ScoringConfig, people: &[InputPerson]) -> Prepared {
    let active = stabilize(config, people);
    let eligible = eligible_ids(config, people, &active);
    let scales = scales_of(config, people, &eligible, &active);
    Prepared { eligible, scales }
}

fn stabilize(config: &ScoringConfig, people: &[InputPerson]) -> HashSet<String> {
    let mut active: HashSet<String> = config
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.factors)
        .filter(|factor| count_with(people, &factor.id, None) >= peers(config))
        .map(|factor| factor.id.clone())
        .collect();
    let limit = active.len() + 1;
    for _ in 0..limit {
        let eligible = eligible_ids(config, people, &active);
        let next: HashSet<String> = active
            .iter()
            .filter(|factor| count_with(people, factor, Some(&eligible)) >= peers(config))
            .cloned()
            .collect();
        if next == active {
            break;
        }
        active = next;
    }
    active
}

fn peers(config: &ScoringConfig) -> usize {
    usize::try_from(config.min_peers).unwrap_or(usize::MAX)
}

fn count_with(people: &[InputPerson], factor: &str, only: Option<&HashSet<String>>) -> usize {
    people
        .iter()
        .filter(|person| only.is_none_or(|ids| ids.contains(person.id.as_str())))
        .filter(|person| finite(person, factor))
        .count()
}

fn eligible_ids(
    config: &ScoringConfig,
    people: &[InputPerson],
    active: &HashSet<String>,
) -> HashSet<String> {
    people
        .iter()
        .filter(|person| is_eligible(config, person, active))
        .map(|person| person.id.clone())
        .collect()
}

fn is_eligible(config: &ScoringConfig, person: &InputPerson, active: &HashSet<String>) -> bool {
    let count = config
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.factors)
        .filter(|factor| active.contains(&factor.id) && finite(person, &factor.id))
        .count();
    count > 0 && count >= usize::try_from(config.min_factors).unwrap_or(usize::MAX)
}

fn finite(person: &InputPerson, factor: &str) -> bool {
    person
        .factors
        .get(factor)
        .is_some_and(|value| value.is_finite())
}

fn scales_of(
    config: &ScoringConfig,
    people: &[InputPerson],
    eligible: &HashSet<String>,
    active: &HashSet<String>,
) -> HashMap<String, Scale> {
    let mut scales = HashMap::new();
    for pillar in &config.pillars {
        for factor in &pillar.factors {
            if !active.contains(&factor.id) {
                continue;
            }
            let values: Vec<f64> = people
                .iter()
                .filter(|person| eligible.contains(person.id.as_str()))
                .filter_map(|person| person.factors.get(&factor.id).copied())
                .filter(|value| value.is_finite())
                .collect();
            if values.len() >= peers(config)
                && let Some(scale) = Scale::new(&values, config.winsor_low, config.winsor_high)
            {
                scales.insert(factor.id.clone(), scale);
            }
        }
    }
    scales
}

impl Scale {
    fn new(values: &[f64], low_percent: u8, high_percent: u8) -> Option<Self> {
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

    fn percentile(&self, raw: f64, higher_is_better: bool) -> f64 {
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

fn score_person(
    config: &ScoringConfig,
    factors: &std::collections::BTreeMap<String, f64>,
    scales: &HashMap<String, Scale>,
) -> Option<Scored> {
    let mut drafts = Vec::with_capacity(config.pillars.len());
    let mut counted = 0usize;
    for pillar in &config.pillars {
        let mut weight = 0.0;
        let mut acc = 0.0;
        let mut shown = Vec::new();
        for factor in &pillar.factors {
            let Some(scale) = scales.get(&factor.id) else {
                continue;
            };
            let Some(raw) = factors
                .get(&factor.id)
                .copied()
                .filter(|value| value.is_finite())
            else {
                continue;
            };
            let higher = factor.direction == Direction::HigherIsBetter;
            let percentile = scale.percentile(raw, higher);
            acc += percentile * f64::from(factor.weight);
            weight += f64::from(factor.weight);
            counted += 1;
            shown.push(FactorScore {
                id: factor.id.clone(),
                label: factor.label.clone(),
                unit: factor.unit.clone(),
                raw,
                percentile,
                median: scale.median,
                weight: Some(factor.weight),
                direction: Some(factor.direction),
                source: Some(factor.source.clone()),
            });
        }
        if weight == 0.0 {
            continue;
        }
        let level_raw = acc / weight;
        let level = round_i32(level_raw).clamp(0, 100);
        drafts.push((pillar, level, level_raw, shown));
    }
    let present: u32 = drafts.iter().map(|draft| u32::from(draft.0.weight)).sum();
    if present == 0 || counted < usize::try_from(config.min_factors).unwrap_or(usize::MAX) {
        return None;
    }
    let share = |weight: u16| f64::from(weight) / f64::from(present);
    let unrounded: Vec<f64> = drafts
        .iter()
        .map(|draft| draft.2 * share(draft.0.weight))
        .collect();
    let total_raw: f64 = unrounded.iter().sum();
    let score = round_i32(total_raw);
    let points = apportion(&unrounded, score);
    let pillars = drafts
        .into_iter()
        .enumerate()
        .map(|(index, (pillar, level, _, shown))| {
            let band = band_of(&config.bands, level);
            PillarScore {
                id: pillar.id.clone(),
                label: pillar.label.clone(),
                weight: u16::try_from(round_i32(share(pillar.weight) * 100.0))
                    .unwrap_or(pillar.weight),
                points: points.get(index).copied().unwrap_or(0),
                level,
                band_id: band.map(|item| item.id.clone()).unwrap_or_default(),
                band_label: band.map(|item| item.label.clone()).unwrap_or_default(),
                factors: shown,
            }
        })
        .collect();
    Some(Scored { score, pillars })
}

/// The band of a person follows the score, which is one rounding of the unrounded pillar points.
/// Pillar points use largest-remainder so they still sum to that score.
fn apportion(unrounded: &[f64], target: i32) -> Vec<i32> {
    let mut points: Vec<i32> = unrounded.iter().copied().map(floor_i32).collect();
    let mut remainder = target - points.iter().sum::<i32>();
    let mut order: Vec<usize> = (0..unrounded.len()).collect();
    let fraction = |index: usize| {
        let value = unrounded.get(index).copied().unwrap_or(0.0);
        if !value.is_finite() {
            return 0.0;
        }
        value - value.floor()
    };
    if remainder > 0 {
        order.sort_by(|&left, &right| {
            fraction(right)
                .total_cmp(&fraction(left))
                .then(left.cmp(&right))
        });
    } else if remainder < 0 {
        order.sort_by(|&left, &right| {
            fraction(left)
                .total_cmp(&fraction(right))
                .then(left.cmp(&right))
        });
    }
    let mut steps = 0usize;
    let limit = order.len().saturating_mul(8).max(1);
    while remainder != 0 && !order.is_empty() && steps < limit {
        let index = order[steps % order.len()];
        if remainder > 0 {
            points[index] += 1;
            remainder -= 1;
        } else {
            points[index] -= 1;
            remainder += 1;
        }
        steps += 1;
    }
    points
}

fn prior_by_id(people: &[InputPerson]) -> HashMap<&str, &InputPerson> {
    people
        .iter()
        .map(|person| (person.id.as_str(), person))
        .collect()
}

fn change_of(
    config: &ScoringConfig,
    person: &InputPerson,
    now: Option<&Scored>,
    prior_person: Option<&InputPerson>,
    now_scales: &HashMap<String, Scale>,
    prior_scales: &HashMap<String, Scale>,
) -> Option<Change> {
    let now = now?;
    let prior_person = prior_person?;
    let was = score_person(config, &prior_person.factors, prior_scales)?;
    let total = now.score - was.score;
    let from_you = counterfactual(config, &person.factors, prior_scales);
    let from_team = counterfactual(config, &prior_person.factors, now_scales);
    let (from_you, from_team) = match (from_you, from_team) {
        (Some(you_score), Some(team_score)) => {
            let you = f64::midpoint(
                f64::from(you_score - was.score),
                f64::from(now.score - team_score),
            );
            let you = round_i32(you);
            Some((Some(you), Some(total - you)))
        }
        _ => None,
    }
    .unwrap_or((None, None));
    Some(Change {
        was: was.score,
        now: now.score,
        total,
        from_you,
        from_team,
        pillars: pillar_deltas(&was.pillars, &now.pillars),
    })
}

fn counterfactual(
    config: &ScoringConfig,
    factors: &std::collections::BTreeMap<String, f64>,
    scales: &HashMap<String, Scale>,
) -> Option<i32> {
    score_person(config, factors, scales).map(|scored| scored.score)
}

fn pillar_deltas(was: &[PillarScore], now: &[PillarScore]) -> Vec<PillarDelta> {
    now.iter()
        .map(|pillar| {
            let earlier = was
                .iter()
                .find(|item| item.id == pillar.id)
                .map_or(0, |item| item.points);
            PillarDelta {
                id: pillar.id.clone(),
                was: earlier,
                now: pillar.points,
                delta: pillar.points - earlier,
            }
        })
        .collect()
}

fn assign_ranks(people: &mut [PersonReport]) {
    let mut order: Vec<usize> = people
        .iter()
        .enumerate()
        .filter(|(_, person)| person.scored)
        .map(|(index, _)| index)
        .collect();
    order.sort_by(|&left, &right| {
        people[right]
            .score
            .unwrap_or(i32::MIN)
            .cmp(&people[left].score.unwrap_or(i32::MIN))
            .then_with(|| people[left].id.cmp(&people[right].id))
    });
    let mut shared = 0u32;
    let mut previous: Option<i32> = None;
    for (place, index) in order.iter().enumerate() {
        let score = people[*index].score.unwrap_or(i32::MIN);
        let rank = if previous == Some(score) {
            shared
        } else {
            shared = u32::try_from(place + 1).unwrap_or(u32::MAX);
            shared
        };
        previous = Some(score);
        people[*index].rank = Some(rank);
    }
    for (place, index) in order.iter().enumerate() {
        let score = people[*index].score.unwrap_or(i32::MIN);
        let better = order[..place]
            .iter()
            .rev()
            .find(|candidate| people[**candidate].score.unwrap_or(i32::MIN) > score);
        people[*index].ahead =
            better.and_then(|better| ahead_of(&people[*better], &people[*index]));
    }
}

fn ahead_of(better: &PersonReport, person: &PersonReport) -> Option<Ahead> {
    let gap = better.score.unwrap_or(0) - person.score.unwrap_or(0);
    if gap <= 0 {
        return None;
    }
    let gap_of = |candidate: &PillarScore| {
        let yours = person
            .pillars
            .iter()
            .find(|item| item.id == candidate.id)
            .map_or(0, |item| item.points);
        candidate.points - yours
    };
    let pillar = better
        .pillars
        .iter()
        .filter(|candidate| gap_of(candidate) > 0)
        .max_by_key(|candidate| gap_of(candidate));
    let Some(pillar) = pillar else {
        return Some(Ahead {
            person_id: better.id.clone(),
            name: better.name.clone(),
            rank: better.rank.unwrap_or(0),
            gap,
            pillar_id: String::new(),
            pillar_label: String::new(),
            factor_id: None,
            factor_label: None,
            unit: None,
            you: None,
            them: None,
        });
    };
    let yours = person.pillars.iter().find(|item| item.id == pillar.id);
    let factor_gap = |factor: &FactorScore| {
        let other = yours
            .and_then(|item| item.factors.iter().find(|one| one.id == factor.id))
            .map_or(0.0, |one| one.percentile);
        factor.percentile - other
    };
    let factor = pillar
        .factors
        .iter()
        .filter(|factor| factor_gap(factor) > 0.0)
        .max_by(|left, right| factor_gap(left).total_cmp(&factor_gap(right)));
    Some(Ahead {
        person_id: better.id.clone(),
        name: better.name.clone(),
        rank: better.rank.unwrap_or(0),
        gap,
        pillar_id: pillar.id.clone(),
        pillar_label: pillar.label.clone(),
        factor_id: factor.map(|item| item.id.clone()),
        factor_label: factor.map(|item| item.label.clone()),
        unit: factor.and_then(|item| item.unit.clone()),
        you: factor.and_then(|item| {
            yours.and_then(|pillar| {
                pillar
                    .factors
                    .iter()
                    .find(|one| one.id == item.id)
                    .map(|one| one.raw)
            })
        }),
        them: factor.map(|item| item.raw),
    })
}

fn context_of(config: &ScoringConfig, person: &InputPerson) -> Vec<ContextValue> {
    config
        .context
        .iter()
        .map(|metric| ContextValue {
            id: metric.id.clone(),
            label: metric.label.clone(),
            description: metric.description.clone(),
            format: match metric.format {
                super::ValueFormat::Number => "number".to_owned(),
                super::ValueFormat::Percent => "percent".to_owned(),
            },
            value: person.context.get(&metric.id).copied(),
        })
        .collect()
}

fn count_scored(people: &[PersonReport]) -> u32 {
    u32::try_from(people.iter().filter(|person| person.scored).count()).unwrap_or(u32::MAX)
}

fn median_score(people: &[PersonReport]) -> Option<i32> {
    let mut scores: Vec<i32> = people.iter().filter_map(|person| person.score).collect();
    if scores.is_empty() {
        return None;
    }
    scores.sort_unstable();
    let mid = scores.len() / 2;
    if scores.len() % 2 == 1 {
        return Some(scores[mid]);
    }
    Some(round_i32(f64::midpoint(
        f64::from(scores[mid - 1]),
        f64::from(scores[mid]),
    )))
}

fn band_of(bands: &[super::Band], score: i32) -> Option<&super::Band> {
    let score = u8::try_from(score.clamp(0, 100)).unwrap_or(0);
    bands
        .iter()
        .filter(|band| band.min <= score)
        .max_by_key(|band| band.min)
}

fn quantile(sorted: &[f64], percent: u8) -> f64 {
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

fn median_of(sorted: &[f64]) -> f64 {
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

fn floor_i32(value: f64) -> i32 {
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

fn round_i32(value: f64) -> i32 {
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
