use std::collections::{HashMap, HashSet};

use super::super::calculate::{ENGINE_VERSION, MetricScore, PersonReport, Report};
use super::super::{Better, Formula, InputPerson, MetricEntry, MetricSource, NoValue};
use super::{formula_of, must_score, pillar};

const CLOSED: &str = "closed";
const STALE: &str = "stale";
const REOPEN: &str = "reopen";
const REVIEWS: &str = "reviews";
const DELIVERY: &str = "delivery";
const QUALITY: &str = "quality";
const TASK_METRICS: [&str; 3] = [CLOSED, STALE, REOPEN];

fn entry(id: &str, better: Better, weight: u16, rule: Option<NoValue>) -> MetricEntry {
    MetricEntry {
        id: id.to_owned(),
        label: id.to_owned(),
        unit: None,
        weight,
        better,
        no_value: rule,
        source: MetricSource::Builtin {
            metric_key: id.to_owned(),
        },
    }
}

fn formula_with_stale(stale: Option<NoValue>) -> Formula {
    formula_of(vec![
        pillar(DELIVERY, 50, vec![entry(CLOSED, Better::More, 100, None)]),
        pillar(
            QUALITY,
            50,
            vec![
                entry(STALE, Better::Less, 50, stale),
                entry(REOPEN, Better::Less, 50, None),
            ],
        ),
    ])
}

fn rules_of(formula: &Formula) -> HashMap<String, NoValue> {
    let mut rules = HashMap::new();
    for pillar in &formula.pillars {
        for metric in &pillar.metrics {
            let derived = if metric.id == REOPEN {
                NoValue::NotApplicable
            } else {
                NoValue::Zero
            };
            rules.insert(metric.id.clone(), metric.no_value.unwrap_or(derived));
        }
    }
    rules
}

fn person(id: &str, values: &[(&str, f64)], no_source_rows: &[&str]) -> InputPerson {
    InputPerson {
        id: id.to_owned(),
        name: id.to_owned(),
        values: values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), *value))
            .collect(),
        no_source_rows: no_source_rows.iter().map(|key| (*key).to_owned()).collect(),
    }
}

fn tracked() -> InputPerson {
    person("tracked", &[(CLOSED, 3.0), (REOPEN, 0.0)], &[])
}

fn untracked() -> InputPerson {
    person("untracked", &[], &TASK_METRICS)
}

fn peers() -> Vec<InputPerson> {
    vec![
        person("busy", &[(CLOSED, 5.0), (STALE, 2.0), (REOPEN, 10.0)], &[]),
        person("slow", &[(CLOSED, 1.0), (STALE, 1.0), (REOPEN, 20.0)], &[]),
    ]
}

fn cohort() -> Vec<InputPerson> {
    let mut people = peers();
    people.push(tracked());
    people.push(untracked());
    people
}

fn run(formula: &Formula, now: &[InputPerson], prior: &[InputPerson]) -> Report {
    must_score(formula, now, prior, &HashSet::new(), &rules_of(formula))
}

fn row<'a>(report: &'a Report, id: &str) -> &'a PersonReport {
    report
        .people
        .iter()
        .find(|person| person.id == id)
        .unwrap_or_else(|| panic!("{id} is on the report"))
}

fn metric_of<'a>(person: &'a PersonReport, id: &str) -> &'a MetricScore {
    person
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.metrics)
        .find(|metric| metric.id == id)
        .unwrap_or_else(|| panic!("{id} is on {}", person.id))
}

#[test]
fn an_empty_less_is_better_count_with_source_rows_is_zero_and_the_best_percentile() {
    let report = run(&formula_with_stale(None), &cohort(), &[]);

    let stale = metric_of(row(&report, "tracked"), STALE);

    assert_eq!(stale.raw, Some(0.0), "{stale:?}");
    assert!(stale.applicable, "{stale:?}");
    assert!(stale.share.is_some(), "{stale:?}");
    for peer in ["busy", "slow"] {
        let theirs = metric_of(row(&report, peer), STALE).percentile;
        assert!(
            stale.percentile > theirs,
            "{stale:?} against {peer} at {theirs}"
        );
    }
}

#[test]
fn an_empty_less_is_better_count_with_no_source_row_is_n_a_with_no_share() {
    let report = run(&formula_with_stale(None), &cohort(), &[]);

    let stale = metric_of(row(&report, "untracked"), STALE);

    assert_eq!(stale.raw, None, "{stale:?}");
    assert!(!stale.applicable, "{stale:?}");
    assert_eq!(stale.share, None, "{stale:?}");
    assert_eq!(stale.no_value, NoValue::Zero, "{stale:?}");
}

#[test]
fn a_person_with_no_source_row_is_not_in_the_scale_of_that_metric() {
    let report = run(&formula_with_stale(None), &cohort(), &[]);

    let median = metric_of(row(&report, "busy"), STALE).median;

    assert_eq!(median, Some(1.0), "the stale values are 0, 1 and 2");
}

#[test]
fn an_empty_more_is_better_count_with_no_source_row_stays_zero_with_no_points() {
    let report = run(&formula_with_stale(None), &cohort(), &[]);

    let closed = metric_of(row(&report, "untracked"), CLOSED);

    assert_eq!(closed.raw, Some(0.0), "{closed:?}");
    assert!(closed.applicable, "{closed:?}");
    assert_eq!(closed.percentile.to_bits(), 0.0_f64.to_bits(), "{closed:?}");
}

#[test]
fn a_person_with_no_row_in_any_source_scores_zero_and_keeps_a_rank() {
    let report = run(&formula_with_stale(None), &cohort(), &[]);

    let untracked = row(&report, "untracked");

    assert!(untracked.scored, "{untracked:?}");
    assert!(!untracked.no_data, "{untracked:?}");
    assert_eq!(untracked.score, Some(0), "{untracked:?}");
    assert!(untracked.rank.is_some(), "{untracked:?}");
    let quality = untracked
        .pillars
        .iter()
        .find(|pillar| pillar.id == QUALITY)
        .unwrap_or_else(|| panic!("the quality pillar is on {untracked:?}"));
    assert!(!quality.applicable, "{quality:?}");
}

#[test]
fn a_stated_zero_rule_keeps_zero_with_no_source_row() {
    let report = run(&formula_with_stale(Some(NoValue::Zero)), &cohort(), &[]);

    let stale = metric_of(row(&report, "untracked"), STALE);

    assert_eq!(stale.raw, Some(0.0), "{stale:?}");
    assert!(stale.applicable, "{stale:?}");
}

#[test]
fn a_less_is_better_rate_with_no_source_row_stays_n_a() {
    let report = run(&formula_with_stale(None), &cohort(), &[]);

    let reopen = metric_of(row(&report, "untracked"), REOPEN);

    assert_eq!(reopen.raw, None, "{reopen:?}");
    assert!(!reopen.applicable, "{reopen:?}");
}

#[test]
fn no_source_row_in_both_windows_moves_no_pillar() {
    let report = run(&formula_with_stale(None), &cohort(), &cohort());

    let change = row(&report, "untracked")
        .change
        .as_ref()
        .unwrap_or_else(|| panic!("untracked has a change"));

    assert_eq!(change.total, 0, "{change:?}");
    for pillar in &change.pillars {
        assert_eq!(pillar.delta, 0, "{change:?}");
    }
}

#[test]
fn each_window_reads_its_own_source_rows() {
    let formula = formula_with_stale(None);
    let mut now = peers();
    now.push(person("late", &[(CLOSED, 2.0)], &[]));
    let mut prior = peers();
    prior.push(person("late", &[], &TASK_METRICS));

    let report = run(&formula, &now, &prior);

    let late = row(&report, "late");
    let change = late
        .change
        .as_ref()
        .unwrap_or_else(|| panic!("late has a change"));
    let quality = change
        .pillars
        .iter()
        .find(|pillar| pillar.id == QUALITY)
        .unwrap_or_else(|| panic!("the quality pillar is on {change:?}"));
    assert_eq!(quality.was, 0, "{change:?}");
    assert!(metric_of(late, STALE).applicable, "{late:?}");
}

fn formula_with_reviews() -> Formula {
    formula_of(vec![pillar(
        QUALITY,
        100,
        vec![
            entry(REVIEWS, Better::More, 50, None),
            entry(STALE, Better::Less, 50, None),
        ],
    )])
}

fn reviewers_with_task_data() -> Vec<InputPerson> {
    vec![
        person("first", &[(REVIEWS, 10.0), (STALE, 2.0)], &[]),
        person("second", &[(REVIEWS, 20.0), (STALE, 1.0)], &[]),
    ]
}

fn reviewers_with_no_task_data() -> Vec<InputPerson> {
    vec![
        person("first", &[(REVIEWS, 10.0)], &[STALE]),
        person("second", &[(REVIEWS, 20.0)], &[STALE]),
    ]
}

#[test]
fn a_source_with_rows_in_one_window_only_moves_no_part_of_an_unchanged_score() {
    let windows = [
        (
            "only now",
            reviewers_with_task_data(),
            reviewers_with_no_task_data(),
        ),
        (
            "only earlier",
            reviewers_with_no_task_data(),
            reviewers_with_task_data(),
        ),
    ];

    for (name, now, prior) in windows {
        let report = run(&formula_with_reviews(), &now, &prior);

        let change = row(&report, "second")
            .change
            .as_ref()
            .unwrap_or_else(|| panic!("second has a change: {name}"));

        assert_eq!((change.was, change.now), (75, 75), "{name}: {change:?}");
        assert_eq!(change.from_this_person, Some(0), "{name}: {change:?}");
        assert_eq!(change.from_peers, Some(0), "{name}: {change:?}");
    }
}

#[test]
fn a_change_of_these_scores_needs_a_new_engine_version() {
    let report = run(&formula_with_stale(None), &cohort(), &[]);

    let scores: Vec<(&str, Option<i32>)> = report
        .people
        .iter()
        .map(|person| (person.id.as_str(), person.score))
        .collect();

    assert_eq!(
        (ENGINE_VERSION, scores),
        (
            1,
            vec![
                ("busy", Some(60)),
                ("slow", Some(35)),
                ("tracked", Some(73)),
                ("untracked", Some(0)),
            ]
        ),
        "The scores of this cohort changed. Raise ENGINE_VERSION in the same change."
    );
}
