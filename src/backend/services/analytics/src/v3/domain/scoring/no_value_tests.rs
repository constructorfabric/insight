use std::collections::{HashMap, HashSet};

use serde_json::json;

use super::super::calculate::{MetricScore, PersonReport, Report};
use super::super::{Better, Formula, MetricEntry, MetricSource, NoValue};
use super::{fill_rules, formula_of, person, score_with_rules};

const STORIES: &str = "stories";
const MERGED: &str = "merged";
const E2E: &str = "e2e";
const REOPEN: &str = "reopen";
const BUGS: &str = "bugs";
const COMMENTS: &str = "comments";
const REVIEWS: &str = "reviews";
const AI_DAYS: &str = "ai-days";
const AI_COST: &str = "ai-cost";
const CHAT: &str = "chat";
const MERGE_RATE: &str = "merge-rate";
const CYCLE: &str = "cycle";
const STALE: &str = "stale";
const LOGGED: &str = "logged";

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

fn test_formula() -> Formula {
    formula_of(vec![
        super::pillar(
            "delivery",
            45,
            vec![
                entry(STORIES, Better::More, 50, None),
                entry(MERGED, Better::More, 25, None),
                entry(E2E, Better::More, 25, None),
            ],
        ),
        super::pillar(
            "quality",
            25,
            vec![
                entry(REOPEN, Better::Less, 50, None),
                entry(BUGS, Better::More, 50, None),
            ],
        ),
        super::pillar(
            "engagement",
            20,
            vec![
                entry(COMMENTS, Better::More, 40, None),
                entry(REVIEWS, Better::More, 30, None),
                entry(AI_DAYS, Better::More, 10, None),
                entry(AI_COST, Better::More, 10, None),
                entry(CHAT, Better::More, 10, Some(NoValue::Zero)),
            ],
        ),
        super::pillar(
            "flow",
            10,
            vec![
                entry(MERGE_RATE, Better::More, 45, None),
                entry(CYCLE, Better::Less, 25, None),
                entry(STALE, Better::Less, 25, None),
                entry(LOGGED, Better::More, 5, None),
            ],
        ),
    ])
}

fn resolved(formula: &Formula) -> HashMap<String, NoValue> {
    let mut rules = HashMap::new();
    for pillar in &formula.pillars {
        for metric in &pillar.metrics {
            let fallback = match metric.id.as_str() {
                REOPEN | MERGE_RATE | CYCLE => NoValue::NotApplicable,
                _ => NoValue::Zero,
            };
            rules.insert(metric.id.clone(), metric.no_value.unwrap_or(fallback));
        }
    }
    rules
}

fn role(stories: &[f64], stale: &[f64]) -> Vec<super::super::InputPerson> {
    stories
        .iter()
        .enumerate()
        .map(|(index, stories)| {
            let mut values = vec![(STORIES, *stories)];
            if let Some(stale) = stale.get(index) {
                values.push((STALE, *stale));
            }
            person(&format!("p{index}"), &values)
        })
        .collect()
}

fn stories_role() -> Vec<super::super::InputPerson> {
    role(
        &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 10.0],
        &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 5.0],
    )
}

fn run(people: &[super::super::InputPerson]) -> Report {
    let formula = test_formula();
    must_score(&formula, people, &[], &HashSet::new(), &resolved(&formula))
}

fn must_score(
    formula: &super::super::Formula,
    now: &[super::super::InputPerson],
    prior: &[super::super::InputPerson],
    fresh: &HashSet<String>,
    rules: &std::collections::HashMap<String, super::super::NoValue>,
) -> Report {
    score_with_rules(formula, now, prior, fresh, rules)
        .unwrap_or_else(|error| panic!("the rules are complete: {error}"))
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

fn pillar_of<'a>(person: &'a PersonReport, id: &str) -> &'a super::super::calculate::PillarScore {
    person
        .pillars
        .iter()
        .find(|pillar| pillar.id == id)
        .unwrap_or_else(|| panic!("{id} is on {}", person.id))
}

fn near(actual: Option<f64>, expected: f64) {
    let Some(actual) = actual else {
        panic!("share is missing, expected {expected}");
    };
    assert!(
        (actual - expected).abs() < 1e-9,
        "{actual} is not {expected}"
    );
}

#[test]
fn scenario_01_a_zero_story_count_is_raw_0_and_scores_no_points() {
    let report = run(&stories_role());
    let stories = metric_of(row(&report, "p0"), STORIES);
    assert_eq!(stories.raw, Some(0.0));
    assert_eq!(stories.percentile.to_bits(), 0.0_f64.to_bits());
    assert!(stories.applicable);
    assert_eq!(stories.no_value, NoValue::Zero);
}

#[test]
fn scenario_02_one_story_is_ahead_of_65_percent() {
    let report = run(&stories_role());
    let stories = metric_of(row(&report, "p6"), STORIES);
    assert_eq!(stories.raw, Some(1.0));
    assert_eq!(stories.percentile.to_bits(), 65.0_f64.to_bits());
}

#[test]
fn scenario_03_ten_stories_are_ahead_of_95_percent() {
    let report = run(&stories_role());
    let stories = metric_of(row(&report, "p9"), STORIES);
    assert_eq!(stories.percentile.to_bits(), 95.0_f64.to_bits());
}

#[test]
fn scenario_04_the_median_uses_every_person_of_the_role() {
    let report = run(&stories_role());
    let stories = metric_of(row(&report, "p9"), STORIES);
    assert_eq!(stories.median, Some(0.0));
}

#[test]
fn scenario_05_to_10_a_missing_zero_metric_is_raw_0_with_no_points() {
    let report = run(&stories_role());
    let person = row(&report, "p0");
    for id in [
        MERGED, E2E, COMMENTS, REVIEWS, AI_DAYS, AI_COST, CHAT, LOGGED,
    ] {
        let metric = metric_of(person, id);
        assert_eq!(metric.raw, Some(0.0), "{id}");
        assert_eq!(metric.percentile.to_bits(), 0.0_f64.to_bits(), "{id}");
        assert_eq!(metric.no_value, NoValue::Zero, "{id}");
    }
}

#[test]
fn scenario_07_a_stated_zero_wins_over_a_not_applicable_fallback() {
    let formula = test_formula();
    let stated = formula
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.metrics)
        .find(|metric| metric.id == CHAT)
        .and_then(|metric| metric.no_value);
    assert_eq!(stated, Some(NoValue::Zero));
    let from_entry = formula
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.metrics)
        .map(|metric| {
            (
                metric.id.clone(),
                metric.no_value.unwrap_or(NoValue::NotApplicable),
            )
        })
        .collect();
    let report = must_score(&formula, &stories_role(), &[], &HashSet::new(), &from_entry);
    let chat = metric_of(row(&report, "p0"), CHAT);
    assert_eq!(chat.raw, Some(0.0));
    assert_eq!(chat.no_value, NoValue::Zero);
}

#[test]
fn scenario_11_a_lone_person_at_0_does_not_score_100() {
    let formula = formula_of(vec![super::pillar(
        "only",
        100,
        vec![entry(STORIES, Better::More, 100, None)],
    )]);
    let report = must_score(
        &formula,
        &[person("ada", &[])],
        &[],
        &HashSet::new(),
        &fill_rules(&formula, NoValue::Zero),
    );
    let stories = metric_of(row(&report, "ada"), STORIES);
    assert_eq!(stories.percentile.to_bits(), 0.0_f64.to_bits());
    assert_eq!(row(&report, "ada").score, Some(0));
}

#[test]
fn scenario_12_no_stale_work_is_ahead_of_70_percent() {
    let report = run(&stories_role());
    let stale = metric_of(row(&report, "p0"), STALE);
    assert_eq!(stale.raw, Some(0.0));
    assert_eq!(stale.percentile.to_bits(), 70.0_f64.to_bits());
    assert_eq!(stale.no_value, NoValue::Zero);
}

#[test]
fn scenario_13_the_most_stale_work_is_ahead_of_5_percent() {
    let report = run(&stories_role());
    let stale = metric_of(row(&report, "p9"), STALE);
    assert_eq!(stale.raw, Some(5.0));
    assert_eq!(stale.percentile.to_bits(), 5.0_f64.to_bits());
}

#[test]
fn scenario_14_a_real_zero_reopen_rate_shares_first_place() {
    let mut people = stories_role();
    for person in &mut people {
        person.values.insert(REOPEN.to_owned(), 0.0);
    }
    people[6].values.insert(REOPEN.to_owned(), 10.0);
    people[7].values.insert(REOPEN.to_owned(), 20.0);
    people[8].values.insert(REOPEN.to_owned(), 30.0);
    people[9].values.insert(REOPEN.to_owned(), 40.0);
    let report = run(&people);
    let reopen = metric_of(row(&report, "p0"), REOPEN);
    assert_eq!(reopen.raw, Some(0.0));
    assert_eq!(reopen.no_value, NoValue::NotApplicable);
    assert!(reopen.applicable);
    assert_eq!(reopen.percentile.to_bits(), 70.0_f64.to_bits());
    near(reopen.share, 50.0);
}

#[test]
fn scenario_15_two_reopens_in_ten_closes_stay_a_value() {
    let mut people = stories_role();
    people[0].values.insert(REOPEN.to_owned(), 20.0);
    let report = run(&people);
    let reopen = metric_of(row(&report, "p0"), REOPEN);
    assert_eq!(reopen.raw, Some(20.0));
    assert!(reopen.applicable);
    assert!(reopen.share.is_some());
}

#[test]
fn scenario_16_no_close_gives_reopen_rate_no_share() {
    let report = run(&stories_role());
    let reopen = metric_of(row(&report, "p0"), REOPEN);
    assert!(reopen.raw.is_none());
    assert!(!reopen.applicable);
    assert!(reopen.share.is_none());
    assert_eq!(reopen.no_value, NoValue::NotApplicable);
}

#[test]
fn scenario_17_a_real_zero_merge_rate_keeps_its_share() {
    let mut people = stories_role();
    for person in &mut people {
        person.values.insert(MERGE_RATE.to_owned(), 50.0);
        person.values.insert(CYCLE.to_owned(), 10.0);
    }
    people[0].values.insert(MERGE_RATE.to_owned(), 0.0);
    let report = run(&people);
    let rate = metric_of(row(&report, "p0"), MERGE_RATE);
    assert_eq!(rate.raw, Some(0.0));
    assert!(rate.applicable);
    assert_eq!(rate.percentile.to_bits(), 5.0_f64.to_bits());
    near(rate.share, 45.0);
}

#[test]
fn scenario_18_no_opened_pr_gives_merge_rate_no_share() {
    let report = run(&stories_role());
    let rate = metric_of(row(&report, "p0"), MERGE_RATE);
    assert!(rate.raw.is_none());
    assert!(!rate.applicable);
    assert!(rate.share.is_none());
}

#[test]
fn scenario_19_no_merged_pr_gives_cycle_time_no_share() {
    let report = run(&stories_role());
    let cycle = metric_of(row(&report, "p0"), CYCLE);
    assert!(cycle.raw.is_none());
    assert!(!cycle.applicable);
    assert!(cycle.share.is_none());
}

#[test]
fn scenario_21_one_absent_metric_spreads_its_share() {
    let mut people = stories_role();
    for person in &mut people {
        person.values.insert(CYCLE.to_owned(), 10.0);
    }
    let report = run(&people);
    let person = row(&report, "p3");
    let flow = pillar_of(person, "flow");
    near(metric_of(person, CYCLE).share, 25.0 / 55.0 * 100.0);
    near(metric_of(person, STALE).share, 25.0 / 55.0 * 100.0);
    near(metric_of(person, LOGGED).share, 5.0 / 55.0 * 100.0);
    assert!(metric_of(person, MERGE_RATE).share.is_none());
    let sum: f64 = flow.metrics.iter().filter_map(|metric| metric.share).sum();
    assert!((sum - 100.0).abs() < 1e-9, "{sum}");
}

#[test]
fn scenario_22_two_absent_metrics_leave_83_and_17_before_display() {
    let mut people = stories_role();
    for person in &mut people {
        person.values.remove(CYCLE);
    }
    let report = run(&people);
    let person = row(&report, "p0");
    near(metric_of(person, STALE).share, 25.0 / 30.0 * 100.0);
    near(metric_of(person, LOGGED).share, 5.0 / 30.0 * 100.0);
    assert!(metric_of(person, MERGE_RATE).share.is_none());
    assert!(metric_of(person, CYCLE).share.is_none());
}

#[test]
fn scenario_25_an_empty_pillar_gives_its_weight_to_the_others() {
    let formula = test_formula();
    let Some(flow) = formula.pillars.iter().find(|pillar| pillar.id == "flow") else {
        panic!("flow is on the formula");
    };
    let mut rules = resolved(&formula);
    for metric in &flow.metrics {
        rules.insert(metric.id.clone(), NoValue::NotApplicable);
    }
    let mut people = stories_role();
    for person in &mut people {
        person.values.remove(STALE);
        person.values.remove(LOGGED);
    }
    let report = must_score(&formula, &people, &[], &HashSet::new(), &rules);
    let person = row(&report, "p0");
    let flow = pillar_of(person, "flow");
    assert!(!flow.applicable);
    assert!(flow.share.is_none());
    assert_eq!(flow.points, 0);
    assert!(flow.band.is_none());
    near(pillar_of(person, "delivery").share, 50.0);
    near(pillar_of(person, "quality").share, 25.0 / 90.0 * 100.0);
    near(pillar_of(person, "engagement").share, 20.0 / 90.0 * 100.0);
}

#[test]
fn scenario_26_no_scoring_pillar_is_no_data_and_leaves_the_rank() {
    let formula = formula_of(vec![super::pillar(
        "only",
        100,
        vec![entry(MERGE_RATE, Better::More, 100, None)],
    )]);
    let people = vec![person("ada", &[]), person("bea", &[(MERGE_RATE, 40.0)])];
    let report = must_score(
        &formula,
        &people,
        &[],
        &HashSet::new(),
        &fill_rules(&formula, NoValue::NotApplicable),
    );
    let ada = row(&report, "ada");
    assert!(ada.no_data);
    assert!(ada.score.is_none());
    assert!(ada.band.is_none());
    assert!(ada.rank.is_none());
    assert!(ada.change.is_none());
    assert!(!ada.scored);
    assert_eq!(report.scored, 1);
    assert_eq!(row(&report, "bea").rank, Some(1));
    assert!(report.median.is_some());
}

#[test]
fn scenario_27_zeros_and_absent_rates_still_score() {
    let report = run(&stories_role());
    let person = row(&report, "p0");
    assert!(!person.no_data);
    assert!(person.scored);
    assert!(person.band.is_some());
    assert_eq!(
        metric_of(person, STALE).percentile.to_bits(),
        70.0_f64.to_bits()
    );
    assert_eq!(person.score, Some(6), "{person:?}");
    let points: i32 = person.pillars.iter().map(|pillar| pillar.points).sum();
    assert_eq!(Some(points), person.score);
}

#[test]
fn scenario_28_the_prior_window_fills_a_zero_the_same_way() {
    let formula = formula_of(vec![super::pillar(
        "only",
        100,
        vec![entry(STORIES, Better::More, 100, None)],
    )]);
    let now = vec![
        person("ada", &[(STORIES, 2.0)]),
        person("bea", &[(STORIES, 4.0)]),
    ];
    let gap = vec![person("ada", &[]), person("bea", &[(STORIES, 4.0)])];
    let zero = vec![
        person("ada", &[(STORIES, 0.0)]),
        person("bea", &[(STORIES, 4.0)]),
    ];
    let rules = fill_rules(&formula, NoValue::Zero);
    let from_gap = must_score(&formula, &now, &gap, &HashSet::new(), &rules);
    let from_zero = must_score(&formula, &now, &zero, &HashSet::new(), &rules);
    assert_eq!(row(&from_gap, "ada").change, row(&from_zero, "ada").change);
}

#[test]
fn scenario_29_the_change_parts_sum_when_one_window_lacks_a_rate() {
    let formula = formula_of(vec![super::pillar(
        "only",
        100,
        vec![
            entry(STORIES, Better::More, 50, None),
            entry(MERGE_RATE, Better::More, 50, None),
        ],
    )]);
    let mut rules = fill_rules(&formula, NoValue::Zero);
    rules.insert(MERGE_RATE.to_owned(), NoValue::NotApplicable);
    let now = vec![
        person("ada", &[(STORIES, 2.0), (MERGE_RATE, 80.0)]),
        person("bea", &[(STORIES, 4.0), (MERGE_RATE, 20.0)]),
    ];
    let prior = vec![
        person("ada", &[(STORIES, 1.0)]),
        person("bea", &[(STORIES, 3.0), (MERGE_RATE, 10.0)]),
    ];
    let report = must_score(&formula, &now, &prior, &HashSet::new(), &rules);
    let Some(change) = row(&report, "ada").change.as_ref() else {
        panic!("ada has a change");
    };
    let from_this_person = change
        .from_this_person
        .unwrap_or_else(|| panic!("from this person is present: {change:?}"));
    let from_peers = change
        .from_peers
        .unwrap_or_else(|| panic!("from the peers is present: {change:?}"));
    assert_ne!(change.total, 0, "{change:?}");
    assert_eq!(from_this_person + from_peers, change.total, "{change:?}");
    assert_eq!((from_this_person, from_peers, change.total), (25, 0, 25));
}

#[test]
fn scenario_30_no_data_in_either_window_has_no_change() {
    let formula = formula_of(vec![super::pillar(
        "only",
        100,
        vec![entry(MERGE_RATE, Better::More, 100, None)],
    )]);
    let rules = fill_rules(&formula, NoValue::NotApplicable);
    let valued = vec![
        person("ada", &[(MERGE_RATE, 10.0)]),
        person("bea", &[(MERGE_RATE, 20.0)]),
    ];
    let empty = vec![person("ada", &[]), person("bea", &[(MERGE_RATE, 20.0)])];
    let current = must_score(&formula, &empty, &valued, &HashSet::new(), &rules);
    assert!(row(&current, "ada").no_data);
    assert!(row(&current, "ada").change.is_none());
    let earlier = must_score(&formula, &valued, &empty, &HashSet::new(), &rules);
    assert!(row(&earlier, "ada").change.is_none());
}

#[test]
fn scenario_31_a_hidden_peer_hides_both_change_parts() {
    let formula = formula_of(vec![super::pillar(
        "only",
        100,
        vec![entry(STORIES, Better::More, 100, None)],
    )]);
    let now = vec![
        person("ada", &[(STORIES, 1.0)]),
        person("bea", &[(STORIES, 2.0)]),
        person("cam", &[(STORIES, 3.0)]),
    ];
    let prior = vec![
        person("ada", &[(STORIES, 2.0)]),
        person("bea", &[(STORIES, 2.0)]),
        person("cam", &[(STORIES, 2.0)]),
    ];
    let report = must_score(
        &formula,
        &now,
        &prior,
        &HashSet::new(),
        &fill_rules(&formula, NoValue::Zero),
    );
    let visible = ["ada".to_owned(), "bea".to_owned()].into_iter().collect();
    let viewed = super::super::calculate::view_for(&report, &visible);
    let Some(change) = row(&viewed, "bea").change.as_ref() else {
        panic!("bea has a change");
    };
    assert!(change.from_peers.is_none());
    assert!(change.from_this_person.is_none());
    assert_eq!(change.total, change.now - change.was);
}

#[test]
fn an_unknown_builtin_calculation_has_no_rule() {
    assert_eq!(
        super::super::calculate::no_value_from_builtin("sum"),
        Some(NoValue::Zero)
    );
    assert_eq!(
        super::super::calculate::no_value_from_builtin("distinct_count"),
        Some(NoValue::Zero)
    );
    for kind in ["ratio", "median", "percentile", "stddev"] {
        assert_eq!(
            super::super::calculate::no_value_from_builtin(kind),
            Some(NoValue::NotApplicable),
            "{kind}"
        );
    }
    assert!(super::super::calculate::no_value_from_builtin("maybe").is_none());
}

#[test]
fn a_stored_formula_without_no_value_parses_and_an_unknown_value_is_refused() {
    let formula = super::super::default_formula();
    let Ok(value) = serde_json::to_value(&formula) else {
        panic!("the formula encodes");
    };
    assert!(value["pillars"][0]["metrics"][0].get("no_value").is_none());
    let Ok(parsed) = super::super::Formula::parse(value.clone()) else {
        panic!("a stored formula parses");
    };
    assert!(parsed.pillars[0].metrics[0].no_value.is_none());

    let mut stated = value.clone();
    stated["pillars"][0]["metrics"][0]["no_value"] = json!("zero");
    let Ok(parsed) = super::super::Formula::parse(stated) else {
        panic!("zero is a rule");
    };
    assert_eq!(parsed.pillars[0].metrics[0].no_value, Some(NoValue::Zero));

    let mut broken = value;
    broken["pillars"][0]["metrics"][0]["no_value"] = json!("maybe");
    assert!(super::super::Formula::parse(broken).is_err());
}

#[test]
fn a_stored_run_without_the_new_fields_still_reads() {
    let report = run(&stories_role());
    let Ok(mut value) = serde_json::to_value(&report) else {
        panic!("the report encodes");
    };
    strip_new_fields(&mut value);
    let Ok(read) = serde_json::from_value::<Report>(value) else {
        panic!("a stored run reads");
    };
    let person = row(&read, "p0");
    assert!(!person.no_data);
    for pillar in &person.pillars {
        assert!(pillar.applicable);
        assert!(pillar.share.is_none());
        for metric in &pillar.metrics {
            assert!(metric.applicable);
            assert!(metric.share.is_none());
            assert_eq!(metric.no_value, NoValue::Zero);
        }
    }
}

fn strip_new_fields(value: &mut serde_json::Value) {
    let Some(people) = value.get_mut("people").and_then(|item| item.as_array_mut()) else {
        return;
    };
    for person in people {
        let Some(object) = person.as_object_mut() else {
            continue;
        };
        object.remove("no_data");
        let Some(pillars) = object
            .get_mut("pillars")
            .and_then(|item| item.as_array_mut())
        else {
            continue;
        };
        for pillar in pillars {
            let Some(object) = pillar.as_object_mut() else {
                continue;
            };
            object.remove("applicable");
            object.remove("share");
            let Some(metrics) = object
                .get_mut("metrics")
                .and_then(|item| item.as_array_mut())
            else {
                continue;
            };
            for metric in metrics {
                let Some(object) = metric.as_object_mut() else {
                    continue;
                };
                object.remove("applicable");
                object.remove("share");
                object.remove("no_value");
            }
        }
    }
}

#[test]
fn scenario_09_a_personal_count_is_zero_and_a_personal_ratio_is_not_applicable() {
    use super::super::calculate::personal_no_value;
    use crate::v3::domain::personal::Calculation;

    assert_eq!(personal_no_value(Calculation::Count), NoValue::Zero);
    assert_eq!(personal_no_value(Calculation::Avg), NoValue::NotApplicable);
    assert_eq!(
        personal_no_value(Calculation::Ratio),
        NoValue::NotApplicable
    );
    let count = MetricEntry {
        source: MetricSource::Personal {
            metric_id: "count-lines".to_owned(),
        },
        ..entry("count-lines", Better::More, 50, None)
    };
    let ratio = MetricEntry {
        source: MetricSource::Personal {
            metric_id: "ratio-lines".to_owned(),
        },
        ..entry("ratio-lines", Better::More, 50, None)
    };
    let formula = formula_of(vec![super::pillar("only", 100, vec![count, ratio])]);
    let mut rules = HashMap::new();
    rules.insert(
        "count-lines".to_owned(),
        personal_no_value(Calculation::Count),
    );
    rules.insert(
        "ratio-lines".to_owned(),
        personal_no_value(Calculation::Ratio),
    );
    let report = must_score(
        &formula,
        &[person("ada", &[])],
        &[],
        &HashSet::new(),
        &rules,
    );
    let counted = metric_of(row(&report, "ada"), "count-lines");
    let rated = metric_of(row(&report, "ada"), "ratio-lines");
    assert_eq!(counted.raw, Some(0.0));
    assert_eq!(counted.percentile.to_bits(), 0.0_f64.to_bits());
    assert!(counted.applicable);
    assert!(rated.raw.is_none());
    assert!(!rated.applicable);
    assert!(rated.share.is_none());
}

#[test]
fn one_person_with_a_less_is_better_zero_scores_above_zero() {
    let formula = formula_of(vec![super::pillar(
        "only",
        100,
        vec![entry(STALE, Better::Less, 100, None)],
    )]);
    let report = must_score(
        &formula,
        &[person("ada", &[(STALE, 0.0)])],
        &[],
        &HashSet::new(),
        &fill_rules(&formula, NoValue::Zero),
    );
    let stale = metric_of(row(&report, "ada"), STALE);
    assert_eq!(stale.raw, Some(0.0));
    assert_eq!(stale.percentile.to_bits(), 100.0_f64.to_bits());
    assert_ne!(row(&report, "ada").score, Some(0));
}

#[test]
fn a_person_with_no_data_does_not_hide_the_change_split() {
    let formula = formula_of(vec![super::pillar(
        "only",
        100,
        vec![entry(MERGE_RATE, Better::More, 100, None)],
    )]);
    let rules = fill_rules(&formula, NoValue::NotApplicable);
    let now = vec![
        person("ada", &[(MERGE_RATE, 10.0)]),
        person("bea", &[(MERGE_RATE, 30.0)]),
        person("cam", &[]),
    ];
    let prior = vec![
        person("ada", &[(MERGE_RATE, 20.0)]),
        person("bea", &[(MERGE_RATE, 20.0)]),
        person("cam", &[]),
    ];
    let report = must_score(&formula, &now, &prior, &HashSet::new(), &rules);
    assert!(row(&report, "cam").no_data);
    assert!(!report.scored_peer_ids.iter().any(|id| id == "cam"));
    assert!(!report.prior_scored_peer_ids.iter().any(|id| id == "cam"));
    let visible = ["ada".to_owned(), "bea".to_owned()].into_iter().collect();
    let viewed = super::super::calculate::view_for(&report, &visible);
    let Some(change) = row(&viewed, "bea").change.as_ref() else {
        panic!("bea has a change");
    };
    assert!(change.from_this_person.is_some(), "{change:?}");
    assert!(change.from_peers.is_some(), "{change:?}");
}

#[test]
fn a_missing_metric_rule_refuses_the_score() {
    use super::super::calculate::ScoreError;

    let formula = formula_of(vec![super::pillar(
        "only",
        100,
        vec![entry(STORIES, Better::More, 100, None)],
    )]);
    let Err(error) = score_with_rules(
        &formula,
        &[person("ada", &[(STORIES, 1.0)])],
        &[],
        &HashSet::new(),
        &HashMap::new(),
    ) else {
        panic!("a missing metric rule refuses the score");
    };
    assert!(matches!(error, ScoreError::MissingMetricRule(_)));
}

#[test]
fn a_rate_nobody_had_in_the_earlier_window_moves_no_score_to_the_person() {
    let formula = formula_of(vec![super::pillar(
        "only",
        100,
        vec![
            entry(STORIES, Better::More, 50, None),
            entry(MERGE_RATE, Better::More, 50, None),
        ],
    )]);
    let mut rules = fill_rules(&formula, NoValue::Zero);
    rules.insert(MERGE_RATE.to_owned(), NoValue::NotApplicable);
    let now = vec![
        person("ada", &[(STORIES, 10.0), (MERGE_RATE, 5.0)]),
        person("bea", &[(STORIES, 20.0), (MERGE_RATE, 9.0)]),
    ];
    let prior = vec![
        person("ada", &[(STORIES, 10.0)]),
        person("bea", &[(STORIES, 20.0)]),
    ];

    let report = must_score(&formula, &now, &prior, &HashSet::new(), &rules);

    for id in ["ada", "bea"] {
        let Some(change) = row(&report, id).change.as_ref() else {
            panic!("{id} has a change");
        };
        assert_eq!(
            (change.total, change.from_this_person, change.from_peers),
            (0, Some(0), Some(0)),
            "{id}: {change:?}"
        );
    }
}
