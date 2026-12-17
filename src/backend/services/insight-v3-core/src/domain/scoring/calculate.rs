use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::scale::{Scale, WINSOR_HIGH, WINSOR_LOW, floor_i32, median_of, round_i32};
use super::{Better, Formula, InputPerson, MetricSource, NoValue};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum ScoreError {
    #[error("role {0} has no rule map")]
    MissingRoleRules(String),
    #[error("metric `{0}` has no rule")]
    MissingMetricRule(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Report {
    pub(crate) formula_version: String,
    pub(crate) show_ranks: bool,
    pub(crate) winsor_low: u8,
    pub(crate) winsor_high: u8,
    pub(crate) scored: u32,
    pub(crate) median: Option<i32>,
    pub(crate) bands: Vec<super::Band>,
    pub(crate) pillars: Vec<PillarHead>,
    pub(crate) people: Vec<PersonReport>,
    pub(crate) scored_peer_ids: Vec<String>,
    pub(crate) prior_scored_peer_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PillarHead {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) weight: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PersonReport {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) scored: bool,
    pub(crate) score: Option<i32>,
    pub(crate) band: Option<String>,
    pub(crate) rank: Option<u32>,
    pub(crate) pillars: Vec<PillarScore>,
    pub(crate) change: Option<Change>,
    #[serde(default)]
    pub(crate) no_data: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PillarScore {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) weight: u16,
    pub(crate) points: i32,
    pub(crate) level: i32,
    pub(crate) band: Option<String>,
    pub(crate) metrics: Vec<MetricScore>,
    #[serde(default = "default_applicable")]
    pub(crate) applicable: bool,
    #[serde(default)]
    pub(crate) share: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct MetricScore {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) unit: Option<String>,
    pub(crate) raw: Option<f64>,
    pub(crate) percentile: f64,
    pub(crate) median: Option<f64>,
    pub(crate) weight: u16,
    pub(crate) better: Better,
    pub(crate) source: MetricSource,
    #[serde(default)]
    pub(crate) no_value: NoValue,
    #[serde(default = "default_applicable")]
    pub(crate) applicable: bool,
    #[serde(default)]
    pub(crate) share: Option<f64>,
}

fn default_applicable() -> bool {
    true
}

pub(crate) fn personal_no_value(calculation: crate::domain::personal::Calculation) -> NoValue {
    use crate::domain::personal::Calculation;
    match calculation {
        Calculation::Sum | Calculation::Count | Calculation::CountDistinct => NoValue::Zero,
        Calculation::Avg
        | Calculation::Min
        | Calculation::Max
        | Calculation::Percentile
        | Calculation::Ratio
        | Calculation::Percent => NoValue::NotApplicable,
    }
}

pub(crate) fn no_value_from_builtin(kind: &str) -> Option<NoValue> {
    match kind {
        "sum" | "distinct_count" => Some(NoValue::Zero),
        "ratio" | "median" | "percentile" | "stddev" => Some(NoValue::NotApplicable),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn stated_rules<'a>(
    formulas: impl IntoIterator<Item = &'a Formula>,
) -> HashMap<String, NoValue> {
    let mut rules = HashMap::new();
    for formula in formulas {
        for pillar in &formula.pillars {
            for metric in &pillar.metrics {
                rules.insert(metric.id.clone(), metric.no_value.unwrap_or(NoValue::Zero));
            }
        }
    }
    rules
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Change {
    pub(crate) was: i32,
    pub(crate) now: i32,
    pub(crate) total: i32,
    pub(crate) from_peers: Option<i32>,
    pub(crate) from_this_person: Option<i32>,
    pub(crate) pillars: Vec<PillarDelta>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PillarDelta {
    pub(crate) id: String,
    pub(crate) was: i32,
    pub(crate) now: i32,
    pub(crate) delta: i32,
}

struct Scored {
    score: i32,
    no_data: bool,
    pillars: Vec<PillarScore>,
}

struct Prepared {
    scales: HashMap<String, Scale>,
    cohort: usize,
}

pub(crate) fn view_for(report: &Report, visible: &HashSet<String>) -> Report {
    let peers_visible = report
        .scored_peer_ids
        .iter()
        .chain(report.prior_scored_peer_ids.iter())
        .all(|id| visible.contains(id));
    let mut people: Vec<PersonReport> = report
        .people
        .iter()
        .filter(|person| visible.contains(&person.id))
        .cloned()
        .collect();
    for person in &mut people {
        person.rank = None;
        if !peers_visible && let Some(change) = person.change.as_mut() {
            change.from_peers = None;
            change.from_this_person = None;
        }
    }
    let medians = metric_medians(&people);
    for person in &mut people {
        for pillar in &mut person.pillars {
            for metric in &mut pillar.metrics {
                metric.median = medians.get(&metric.id).copied().flatten();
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

pub(crate) fn score(
    formula: &Formula,
    now: &[InputPerson],
    prior: &[InputPerson],
    fresh: &HashSet<String>,
    rules: &HashMap<String, NoValue>,
) -> Result<Report, ScoreError> {
    let current = prepare(formula, now, rules)?;
    let earlier = prepare(formula, prior, rules)?;
    let prior_people = prior_by_id(prior);
    let mut prior_scored_peer_ids = Vec::new();
    for person in prior {
        let body = score_person(formula, &person.values, &earlier, rules)?;
        if !body.no_data {
            prior_scored_peer_ids.push(person.id.clone());
        }
    }
    let mut people = Vec::with_capacity(now.len());
    for person in now {
        let body = score_person(formula, &person.values, &current, rules)?;
        let no_data = body.no_data;
        let change = if no_data || fresh.contains(&person.id) {
            None
        } else {
            change_of(
                formula,
                person,
                &body,
                prior_people.get(person.id.as_str()).copied(),
                &current,
                &earlier,
                rules,
            )?
        };
        people.push(PersonReport {
            id: person.id.clone(),
            name: person.name.clone(),
            scored: !no_data,
            score: if no_data { None } else { Some(body.score) },
            band: if no_data {
                None
            } else {
                band_name(&formula.bands, body.score)
            },
            rank: None,
            pillars: body.pillars,
            change,
            no_data,
        });
    }
    assign_ranks(&mut people);
    let scored_peer_ids = people
        .iter()
        .filter(|person| person.scored)
        .map(|person| person.id.clone())
        .collect();
    Ok(Report {
        formula_version: formula.version.clone(),
        show_ranks: formula.show_ranks,
        winsor_low: WINSOR_LOW,
        winsor_high: WINSOR_HIGH,
        scored: count_scored(&people),
        median: median_score(&people),
        bands: formula.bands.clone(),
        pillars: formula
            .pillars
            .iter()
            .map(|pillar| PillarHead {
                id: pillar.id.clone(),
                name: pillar.name.clone(),
                weight: pillar.weight,
            })
            .collect(),
        people,
        scored_peer_ids,
        prior_scored_peer_ids,
    })
}

fn prepare(
    formula: &Formula,
    people: &[InputPerson],
    rules: &HashMap<String, NoValue>,
) -> Result<Prepared, ScoreError> {
    Ok(Prepared {
        scales: scales_of(formula, people, rules)?,
        cohort: people.len(),
    })
}

fn scales_of(
    formula: &Formula,
    people: &[InputPerson],
    rules: &HashMap<String, NoValue>,
) -> Result<HashMap<String, Scale>, ScoreError> {
    if people.is_empty() {
        return Ok(HashMap::new());
    }
    let mut scales = HashMap::new();
    for pillar in &formula.pillars {
        for metric in &pillar.metrics {
            let rule = rule_of(rules, &metric.id)?;
            let values: Vec<f64> = people
                .iter()
                .filter_map(|person| reading(&person.values, &metric.id, rule))
                .collect();
            if let Some(scale) = Scale::new(&values, WINSOR_LOW, WINSOR_HIGH) {
                scales.insert(metric.id.clone(), scale);
            }
        }
    }
    Ok(scales)
}

struct PillarDraft {
    id: String,
    name: String,
    weight: u16,
    applicable: bool,
    level: i32,
    level_raw: f64,
    metrics: Vec<MetricScore>,
}

fn score_person(
    formula: &Formula,
    values: &std::collections::BTreeMap<String, f64>,
    prepared: &Prepared,
    rules: &HashMap<String, NoValue>,
) -> Result<Scored, ScoreError> {
    let drafts = formula
        .pillars
        .iter()
        .map(|pillar| pillar_draft(pillar, values, prepared, rules))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(finish_person(formula, drafts))
}

fn pillar_draft(
    pillar: &super::Pillar,
    values: &std::collections::BTreeMap<String, f64>,
    prepared: &Prepared,
    rules: &HashMap<String, NoValue>,
) -> Result<PillarDraft, ScoreError> {
    let rows: Vec<MetricScore> = pillar
        .metrics
        .iter()
        .map(|metric| metric_row(metric, values, prepared, rules))
        .collect::<Result<Vec<_>, _>>()?;
    let scoring_weight = rows
        .iter()
        .filter(|metric| metric.applicable)
        .map(|metric| u32::from(metric.weight))
        .sum();
    let mut level_raw = 0.0;
    let metrics = rows
        .into_iter()
        .map(|mut metric| {
            metric.share = share_pct(metric.weight, scoring_weight, metric.applicable);
            if let Some(share) = metric.share {
                level_raw += metric.percentile * share;
            }
            metric
        })
        .collect();
    let applicable = scoring_weight > 0;
    let level_raw = if applicable { level_raw / 100.0 } else { 0.0 };
    Ok(PillarDraft {
        id: pillar.id.clone(),
        name: pillar.name.clone(),
        weight: pillar.weight,
        applicable,
        level: if applicable {
            round_i32(level_raw).clamp(0, 100)
        } else {
            0
        },
        level_raw,
        metrics,
    })
}

fn metric_row(
    metric: &super::MetricEntry,
    values: &std::collections::BTreeMap<String, f64>,
    prepared: &Prepared,
    rules: &HashMap<String, NoValue>,
) -> Result<MetricScore, ScoreError> {
    let rule = rule_of(rules, &metric.id)?;
    let raw = reading(values, &metric.id, rule);
    let scale = prepared.scales.get(&metric.id);
    let applicable = match rule {
        NoValue::Zero => raw.is_some(),
        NoValue::NotApplicable => raw.is_some() && scale.is_some(),
    };
    let percentile = raw.filter(|_| applicable).map_or(0.0, |value| {
        percentile_of(rule, metric.better, value, scale, prepared.cohort)
    });
    Ok(MetricScore {
        id: metric.id.clone(),
        label: metric.label.clone(),
        unit: metric.unit.clone(),
        raw,
        percentile,
        median: scale.map(|item| item.median),
        weight: metric.weight,
        better: metric.better,
        source: metric.source.clone(),
        no_value: rule,
        applicable,
        share: None,
    })
}

fn finish_person(formula: &Formula, drafts: Vec<PillarDraft>) -> Scored {
    let scoring_weight: u32 = drafts
        .iter()
        .filter(|draft| draft.applicable)
        .map(|draft| u32::from(draft.weight))
        .sum();
    if scoring_weight == 0 {
        let pillars = drafts
            .into_iter()
            .map(|draft| scored_pillar(formula, draft, None, 0))
            .collect();
        return Scored {
            score: 0,
            no_data: true,
            pillars,
        };
    }

    let mut unrounded = Vec::new();
    let mut shares = Vec::with_capacity(drafts.len());
    for draft in &drafts {
        let share = share_pct(draft.weight, scoring_weight, draft.applicable);
        if let Some(share) = share {
            unrounded.push(draft.level_raw * share / 100.0);
        }
        shares.push(share);
    }
    let total = round_i32(unrounded.iter().sum());
    let given = apportion(&unrounded, total);
    let mut cursor = 0;
    let pillars = drafts
        .into_iter()
        .zip(shares)
        .map(|(draft, share)| {
            let points = if draft.applicable {
                let points = given.get(cursor).copied().unwrap_or(0);
                cursor += 1;
                points
            } else {
                0
            };
            scored_pillar(formula, draft, share, points)
        })
        .collect();
    Scored {
        score: total,
        no_data: false,
        pillars,
    }
}

fn scored_pillar(
    formula: &Formula,
    draft: PillarDraft,
    share: Option<f64>,
    points: i32,
) -> PillarScore {
    let band = if draft.applicable {
        band_name(&formula.bands, draft.level)
    } else {
        None
    };
    PillarScore {
        id: draft.id,
        name: draft.name,
        weight: draft.weight,
        points,
        level: draft.level,
        band,
        metrics: draft.metrics,
        applicable: draft.applicable,
        share,
    }
}

fn reading(
    values: &std::collections::BTreeMap<String, f64>,
    metric_id: &str,
    rule: NoValue,
) -> Option<f64> {
    let raw = values
        .get(metric_id)
        .copied()
        .filter(|value| value.is_finite());
    match (raw, rule) {
        (None, NoValue::Zero) => Some(0.0),
        (None, NoValue::NotApplicable) => None,
        (Some(value), NoValue::Zero | NoValue::NotApplicable) => Some(value),
    }
}

fn rule_of(rules: &HashMap<String, NoValue>, metric_id: &str) -> Result<NoValue, ScoreError> {
    rules
        .get(metric_id)
        .copied()
        .ok_or_else(|| ScoreError::MissingMetricRule(metric_id.to_owned()))
}

fn share_pct(weight: u16, scoring_weight: u32, applicable: bool) -> Option<f64> {
    if !applicable || scoring_weight == 0 {
        return None;
    }
    Some(f64::from(weight) / f64::from(scoring_weight) * 100.0)
}

fn percentile_of(
    rule: NoValue,
    better: Better,
    raw: f64,
    scale: Option<&Scale>,
    cohort: usize,
) -> f64 {
    // INVARIANT: a raw 0 where more is better returns percentile 0 before the clip.
    // A cohort of 1 does not replace that 0.
    if rule == NoValue::Zero && better == Better::More && raw == 0.0 {
        return 0.0;
    }
    let Some(scale) = scale else {
        return 0.0;
    };
    percentile_for(scale, raw, better, cohort)
}

fn percentile_for(scale: &Scale, raw: f64, better: Better, cohort: usize) -> f64 {
    if cohort == 1 {
        return 100.0;
    }
    scale.percentile(raw, better == Better::More)
}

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
    formula: &Formula,
    person: &InputPerson,
    now: &Scored,
    prior_person: Option<&InputPerson>,
    current: &Prepared,
    earlier: &Prepared,
    rules: &HashMap<String, NoValue>,
) -> Result<Option<Change>, ScoreError> {
    if now.no_data {
        return Ok(None);
    }
    let Some(prior_person) = prior_person else {
        return Ok(None);
    };
    let was = score_person(formula, &prior_person.values, earlier, rules)?;
    if was.no_data {
        return Ok(None);
    }
    let on_prior_scales = score_person(formula, &person.values, earlier, rules)?;
    let on_current_scales = score_person(formula, &prior_person.values, current, rules)?;
    if on_prior_scales.no_data || on_current_scales.no_data {
        return Ok(None);
    }
    let total = now.score - was.score;
    let you = f64::midpoint(
        f64::from(on_prior_scales.score - was.score),
        f64::from(now.score - on_current_scales.score),
    );
    let from_this_person = round_i32(you);
    Ok(Some(Change {
        was: was.score,
        now: now.score,
        total,
        from_peers: Some(total - from_this_person),
        from_this_person: Some(from_this_person),
        pillars: pillar_deltas(&was.pillars, &now.pillars),
    }))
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
}

fn metric_medians(people: &[PersonReport]) -> HashMap<String, Option<f64>> {
    let mut raws: HashMap<String, Vec<f64>> = HashMap::new();
    for person in people {
        for pillar in &person.pillars {
            for metric in &pillar.metrics {
                let entry = raws.entry(metric.id.clone()).or_default();
                if let Some(raw) = metric.raw.filter(|value| value.is_finite()) {
                    entry.push(raw);
                }
            }
        }
    }
    raws.into_iter()
        .map(|(id, mut values)| {
            if values.is_empty() {
                return (id, None);
            }
            values.sort_by(f64::total_cmp);
            (id, Some(median_of(&values)))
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

fn band_name(bands: &[super::Band], score: i32) -> Option<String> {
    let score = u8::try_from(score.clamp(0, 100)).unwrap_or(0);
    bands
        .iter()
        .filter(|band| band.from <= score && score <= band.to)
        .max_by_key(|band| band.from)
        .map(|band| band.name.clone())
}
