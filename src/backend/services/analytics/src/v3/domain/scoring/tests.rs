use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::NaiveDate;
use serde_json::json;
use uuid::Uuid;

use super::assemble::{RawValue, RosterPerson, assemble_by_role, roster_of};
use super::calculate::{score as score_with_rules, view_for};
use super::formula::{
    DELIVERY_PILLAR_ID, ENGAGEMENT_PILLAR_ID, IC_FORMULA_ID, MANAGER_FORMULA_ID, QUALITY_PILLAR_ID,
};
use super::publish::{PreparedRun, ReportChoice, RoleInput, RunBuild, prepare_run, select_report};
use super::roles::{
    AdminMain, MainRoleRule, PersonField, PersonRole, ResolvedMain, RoleCase, RoleKind, RoleSource,
    after_role_deleted, apply_main_resolution, apply_run_resolutions, change_allowed,
    normalize_rule, peers_of, resolve_main_roles, score_assigned_roles,
};
use super::scale::Scale;
use super::{
    Band, Better, Formula, IC_ROLE_ID, InputPerson, MANAGER_ROLE_ID, MetricEntry, MetricSource,
    NoValue, Pillar, default_formula, manager_formula, source_key,
};

fn score(
    formula: &Formula,
    now: &[InputPerson],
    prior: &[InputPerson],
    fresh: &HashSet<String>,
) -> super::calculate::Report {
    must_score(
        formula,
        now,
        prior,
        fresh,
        &fill_rules(formula, NoValue::Zero),
    )
}

fn must_score(
    formula: &Formula,
    now: &[InputPerson],
    prior: &[InputPerson],
    fresh: &HashSet<String>,
    rules: &HashMap<String, NoValue>,
) -> super::calculate::Report {
    score_with_rules(formula, now, prior, fresh, rules)
        .unwrap_or_else(|error| panic!("the rules are complete: {error}"))
}

fn fill_rules(formula: &Formula, rule: NoValue) -> HashMap<String, NoValue> {
    let mut rules = HashMap::new();
    for pillar in &formula.pillars {
        for metric in &pillar.metrics {
            rules.insert(metric.id.clone(), rule);
        }
    }
    rules
}

fn rules_by_role(rules: &HashMap<String, NoValue>) -> HashMap<Uuid, HashMap<String, NoValue>> {
    [IC_ROLE_ID, MANAGER_ROLE_ID]
        .into_iter()
        .map(|role| (role, rules.clone()))
        .collect()
}

fn stated_by_role(roles: &[RoleInput]) -> HashMap<Uuid, HashMap<String, NoValue>> {
    roles
        .iter()
        .filter_map(|role| {
            let formula = role.formula.as_ref()?;
            Some((
                role.id,
                super::calculate::stated_rules(std::iter::once(formula)),
            ))
        })
        .collect()
}

fn default_rules(formula: &Formula) -> HashMap<String, NoValue> {
    let mut rules = HashMap::new();
    for pillar in &formula.pillars {
        for metric in &pillar.metrics {
            let from_key = match &metric.source {
                MetricSource::Builtin { metric_key }
                    if metric_key == "git.default_branch_merge_rate"
                        || metric_key == "tasks.reopen_rate" =>
                {
                    NoValue::NotApplicable
                }
                MetricSource::Builtin { .. } | MetricSource::Personal { .. } => NoValue::Zero,
            };
            rules.insert(metric.id.clone(), metric.no_value.unwrap_or(from_key));
        }
    }
    rules
}

const METRIC_A: &str = "00000000-0000-4000-8000-000000000101";
const METRIC_B: &str = "00000000-0000-4000-8000-000000000102";
const PILLAR_A: &str = "00000000-0000-4000-8000-0000000000d1";
const PILLAR_B: &str = "00000000-0000-4000-8000-0000000000d2";
const FORMULA_ID: &str = "00000000-0000-4000-8000-0000000000b1";

fn day(year: i32, month: u32, day_of_month: u32) -> NaiveDate {
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day_of_month) else {
        panic!("date {year}-{month}-{day_of_month}");
    };
    date
}

fn person(id: &str, values: &[(&str, f64)]) -> InputPerson {
    InputPerson {
        id: id.to_owned(),
        name: id.to_owned(),
        values: values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), *value))
            .collect(),
        no_source_rows: BTreeSet::new(),
    }
}

fn metric(id: &str, key: &str, better: Better, weight: u16) -> MetricEntry {
    MetricEntry {
        id: id.to_owned(),
        label: id.to_owned(),
        unit: None,
        weight,
        better,
        no_value: None,
        source: MetricSource::Builtin {
            metric_key: key.to_owned(),
        },
    }
}

fn pillar(id: &str, weight: u16, metrics: Vec<MetricEntry>) -> Pillar {
    Pillar {
        id: id.to_owned(),
        name: id.to_owned(),
        weight,
        metrics,
    }
}

fn two_bands() -> Vec<Band> {
    vec![
        Band {
            name: "Building".to_owned(),
            from: 0,
            to: 49,
        },
        Band {
            name: "Strong".to_owned(),
            from: 50,
            to: 100,
        },
    ]
}

fn formula_of(pillars: Vec<Pillar>) -> Formula {
    Formula {
        id: FORMULA_ID.to_owned(),
        version: "2.0".to_owned(),
        show_ranks: true,
        bands: two_bands(),
        pillars,
    }
}

fn one_metric(better: Better) -> Formula {
    formula_of(vec![pillar(
        PILLAR_A,
        100,
        vec![metric(METRIC_A, "git.merged", better, 100)],
    )])
}

fn two_metrics() -> Formula {
    formula_of(vec![pillar(
        PILLAR_A,
        100,
        vec![
            metric(METRIC_A, "git.merged", Better::More, 50),
            metric(METRIC_B, "git.reviews", Better::More, 50),
        ],
    )])
}

fn score_of(report: &super::calculate::Report, id: &str) -> i32 {
    report
        .people
        .iter()
        .find(|person| person.id == id)
        .and_then(|person| person.score)
        .unwrap_or_else(|| panic!("{id} has a score: {report:?}"))
}

fn rule(field: Option<&str>, cases: Vec<RoleCase>, default_role: Option<Uuid>) -> MainRoleRule {
    MainRoleRule {
        id: Uuid::nil(),
        source: Some("bamboohr".to_owned()),
        field: field.map(str::to_owned),
        cases,
        default_role_id: default_role,
    }
}

fn case(pattern: &str, role: Uuid) -> RoleCase {
    RoleCase {
        regex: pattern.to_owned(),
        role_id: role,
    }
}

fn field(person: &str, value: Option<&str>) -> PersonField {
    PersonField {
        person_id: person.to_owned(),
        value: value.map(str::to_owned),
    }
}

fn admin(person: &str, role: Option<Uuid>) -> AdminMain {
    AdminMain {
        person_id: person.to_owned(),
        role_id: role,
    }
}

fn resolved_of(
    people: &[PersonField],
    rule: &MainRoleRule,
    admin: &[AdminMain],
) -> Vec<ResolvedMain> {
    let Ok(resolved) = resolve_main_roles(rule, people, admin) else {
        panic!("the rule is valid");
    };
    resolved
}

fn role_of(resolved: &[ResolvedMain], person: &str) -> Option<Uuid> {
    resolved
        .iter()
        .find(|item| item.person_id == person)
        .and_then(|item| item.role_id)
}

fn open_main<'a>(rows: &'a [PersonRole], person: &str) -> Vec<&'a PersonRole> {
    rows.iter()
        .filter(|row| {
            row.person_id == person && row.kind == RoleKind::Main && row.valid_to.is_none()
        })
        .collect()
}

#[test]
fn an_admin_assignment_wins_over_a_regex_case() {
    let cases = vec![case("lead", MANAGER_ROLE_ID)];
    let people = vec![field("ada", Some("Team Lead"))];
    let resolved = resolved_of(
        &people,
        &rule(Some("job_title"), cases, None),
        &[admin("ada", Some(IC_ROLE_ID))],
    );

    assert_eq!(role_of(&resolved, "ada"), Some(IC_ROLE_ID));
    assert_eq!(resolved[0].source, Some(RoleSource::Admin));
}

#[test]
fn the_first_matching_case_wins() {
    let cases = vec![case("lead", MANAGER_ROLE_ID), case(".*", IC_ROLE_ID)];
    let people = vec![field("ada", Some("Team Lead"))];
    let resolved = resolved_of(&people, &rule(Some("job_title"), cases, None), &[]);

    assert_eq!(role_of(&resolved, "ada"), Some(MANAGER_ROLE_ID));
}

#[test]
fn a_role_match_ignores_letter_case() {
    let cases = vec![case("lead", MANAGER_ROLE_ID)];
    let people = vec![
        field("ada", Some("Team Lead")),
        field("bea", Some("LEAD")),
        field("cam", Some("lead")),
    ];
    let resolved = resolved_of(&people, &rule(Some("job_title"), cases, None), &[]);

    for person in ["ada", "bea", "cam"] {
        assert_eq!(
            role_of(&resolved, person),
            Some(MANAGER_ROLE_ID),
            "{person}"
        );
    }
}

#[test]
fn no_match_and_no_default_gives_no_main_role() {
    let cases = vec![case("lead", MANAGER_ROLE_ID)];
    let people = vec![field("ada", Some("Engineer"))];
    let resolved = resolved_of(&people, &rule(Some("job_title"), cases, None), &[]);

    assert_eq!(role_of(&resolved, "ada"), None);
    assert_eq!(resolved[0].source, None);
}

#[test]
fn no_field_and_a_default_gives_that_role_to_each_person() {
    let people = vec![field("ada", Some("Team Lead")), field("bea", None)];
    let resolved = resolved_of(
        &people,
        &rule(None, vec![case("lead", MANAGER_ROLE_ID)], Some(IC_ROLE_ID)),
        &[],
    );

    assert_eq!(role_of(&resolved, "ada"), Some(IC_ROLE_ID));
    assert_eq!(resolved[0].source, Some(RoleSource::Default));
    assert_eq!(role_of(&resolved, "bea"), Some(IC_ROLE_ID));
}

#[test]
fn an_invalid_regex_is_refused() {
    let mut broken = rule(Some("job_title"), vec![case("(", MANAGER_ROLE_ID)], None);
    let error = normalize_rule(&mut broken);
    let Err(super::roles::RuleError::InvalidRegex { case: index }) = error else {
        panic!("an open group is refused: {error:?}");
    };
    assert_eq!(index, 1);

    let mut empty = rule(Some("job_title"), vec![case("  ", IC_ROLE_ID)], None);
    assert!(matches!(
        normalize_rule(&mut empty),
        Err(super::roles::RuleError::EmptyRegex { case: 1 })
    ));
}

#[test]
fn an_admin_no_main_role_wins_over_the_rule_and_the_default() {
    let cases = vec![case("lead", MANAGER_ROLE_ID)];
    let people = vec![field("ada", Some("Lead"))];
    let resolved = resolved_of(
        &people,
        &rule(Some("job_title"), cases, Some(IC_ROLE_ID)),
        &[admin("ada", None)],
    );

    assert_eq!(role_of(&resolved, "ada"), None);
    assert_eq!(resolved[0].source, Some(RoleSource::Admin));
}

#[test]
fn a_formula_with_uuid_ids_parses_and_the_default_ids_stay_stable() {
    let formula = default_formula();
    let Ok(value) = serde_json::to_value(&formula) else {
        panic!("the default formula encodes");
    };
    let Ok(parsed) = Formula::parse(value.clone()) else {
        panic!("the default formula parses");
    };

    assert_eq!(parsed, formula);
    assert_eq!(parsed.id, IC_FORMULA_ID.to_string());
    assert_eq!(manager_formula().id, MANAGER_FORMULA_ID.to_string());
    assert_eq!(parsed.version, "2.2");
    assert_eq!(parsed.pillars[0].id, DELIVERY_PILLAR_ID.to_string());
    assert_eq!(parsed.pillars[1].id, QUALITY_PILLAR_ID.to_string());
    assert_eq!(parsed.pillars[2].id, ENGAGEMENT_PILLAR_ID.to_string());
    assert!(parsed.show_ranks);
    assert_eq!(parsed.bands[0].name, "Building");
    assert_eq!(parsed.bands[0].from, 0);
    assert_eq!(parsed.bands[0].to, 29);
    assert_eq!(parsed.pillars[0].metrics[0].better, Better::More);
    assert_eq!(parsed.pillars[1].metrics[1].better, Better::Less);

    let mut again = value.clone();
    again["min_peers"] = json!(4);
    let Err(error) = Formula::parse(again) else {
        panic!("min_peers is refused");
    };
    assert!(error.to_string().contains("min_peers"), "{error}");

    let mut factors = value;
    factors["min_factors"] = json!(3);
    let Err(error) = Formula::parse(factors) else {
        panic!("min_factors is refused");
    };
    assert!(error.to_string().contains("min_factors"), "{error}");
}

#[test]
fn a_slug_id_is_refused() {
    let mut formula = one_metric(Better::More);
    formula.pillars[0].id = "delivery".to_owned();
    let Ok(value) = serde_json::to_value(&formula) else {
        panic!("the formula encodes");
    };
    let Err(error) = Formula::parse(value) else {
        panic!("a slug is not a UUID");
    };
    assert!(error.to_string().contains("UUID"), "{error}");
}

#[test]
fn the_v1_percentile_keeps_ties_and_the_winsor_clip() {
    let tied = percentile_of(&[1.0, 1.0, 2.0], 0, 100, 1.0, true);
    assert!((tied - 100.0 / 3.0).abs() < 1e-9, "{tied}");

    let alone = percentile_of(&[5.0], 5, 95, 5.0, true);
    assert_eq!(alone.to_bits(), 50.0_f64.to_bits());

    let values = [1.0, 2.0, 3.0, 4.0, 1000.0];
    let top = percentile_of(&values, 0, 50, 1000.0, true);
    let next = percentile_of(&values, 0, 50, 4.0, true);
    assert_eq!(top.to_bits(), next.to_bits());
}

fn percentile_of(values: &[f64], low: u8, high: u8, raw: f64, higher_is_better: bool) -> f64 {
    let Some(scale) = Scale::new(values, low, high) else {
        panic!("a sample has a scale");
    };
    scale.percentile(raw, higher_is_better)
}

#[test]
fn one_person_in_a_role_scores_100_on_a_value_and_0_with_none() {
    let formula = one_metric(Better::More);
    let valued = score(
        &formula,
        &[person("ada", &[(METRIC_A, 4.0)])],
        &[],
        &HashSet::new(),
    );
    assert_eq!(score_of(&valued, "ada"), 100);
    assert_eq!(
        valued.people[0].pillars[0].metrics[0].percentile.to_bits(),
        100.0_f64.to_bits()
    );

    let empty = score(&formula, &[person("ada", &[])], &[], &HashSet::new());
    assert_eq!(score_of(&empty, "ada"), 0);
    assert!(empty.people[0].scored);
    assert!(!empty.people[0].no_data);
    let metric = &empty.people[0].pillars[0].metrics[0];
    assert_eq!(metric.raw, Some(0.0));
    assert_eq!(metric.percentile.to_bits(), 0.0_f64.to_bits());

    let absent = must_score(
        &formula,
        &[person("ada", &[])],
        &[],
        &HashSet::new(),
        &fill_rules(&formula, NoValue::NotApplicable),
    );
    assert!(absent.people[0].no_data, "{absent:?}");
    assert!(absent.people[0].score.is_none());
    assert!(absent.people[0].pillars[0].metrics[0].raw.is_none());
}

#[test]
fn each_role_uses_only_its_own_people() {
    let formula = one_metric(Better::More);
    let people = vec![
        person("ada", &[(METRIC_A, 1.0)]),
        person("bea", &[(METRIC_A, 2.0)]),
        person("cam", &[(METRIC_A, 3.0)]),
    ];
    let rows = vec![
        main_row("ada", Some(IC_ROLE_ID)),
        main_row("bea", Some(IC_ROLE_ID)),
        main_row("cam", Some(MANAGER_ROLE_ID)),
        additional_row("ada", MANAGER_ROLE_ID),
    ];
    let resolved = rules_by_role(&fill_rules(&formula, NoValue::Zero));
    let reports = score_assigned_roles(
        &[
            (IC_ROLE_ID, Some(&formula)),
            (MANAGER_ROLE_ID, Some(&formula)),
        ],
        &for_roles(&people),
        &HashMap::new(),
        &rows,
        &HashSet::new(),
        &resolved,
    )
    .unwrap_or_else(|error| panic!("the rules are complete: {error}"));

    let ic = reports.iter().find(|item| item.role_id == IC_ROLE_ID);
    let manager = reports.iter().find(|item| item.role_id == MANAGER_ROLE_ID);
    let (Some(ic), Some(manager)) = (ic, manager) else {
        panic!("both roles have a report");
    };
    assert_eq!(score_of(&ic.report, "ada"), 25, "two IC peers");
    assert_eq!(score_of(&ic.report, "bea"), 75);
    assert!(ic.report.people.iter().all(|person| person.id != "cam"));
    assert_eq!(score_of(&manager.report, "ada"), 25, "ada and cam");
    assert_eq!(score_of(&manager.report, "cam"), 75);
    assert_ne!(
        score_of(&ic.report, "ada"),
        score_of(&manager.report, "cam")
    );
}

#[test]
fn a_role_with_no_formula_has_no_report() {
    let formula = one_metric(Better::More);
    let people = vec![person("ada", &[(METRIC_A, 1.0)])];
    let rows = vec![main_row("ada", Some(IC_ROLE_ID))];
    let resolved = rules_by_role(&fill_rules(&formula, NoValue::Zero));
    let reports = score_assigned_roles(
        &[(IC_ROLE_ID, Some(&formula)), (MANAGER_ROLE_ID, None)],
        &for_roles(&people),
        &HashMap::new(),
        &rows,
        &HashSet::new(),
        &resolved,
    )
    .unwrap_or_else(|error| panic!("the rules are complete: {error}"));

    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].role_id, IC_ROLE_ID);
}

#[test]
fn a_role_with_no_rule_map_refuses_the_run() {
    use super::calculate::ScoreError;

    let formula = one_metric(Better::More);
    let people = vec![person("ada", &[(METRIC_A, 1.0)])];
    let rows = vec![main_row("ada", Some(IC_ROLE_ID))];
    let Err(error) = score_assigned_roles(
        &[(IC_ROLE_ID, Some(&formula))],
        &for_roles(&people),
        &HashMap::new(),
        &rows,
        &HashSet::new(),
        &HashMap::new(),
    ) else {
        panic!("a role with no rule map refuses the run");
    };
    assert!(matches!(error, ScoreError::MissingRoleRules(_)));
}

#[test]
fn a_person_with_no_main_role_is_not_a_peer() {
    let formula = one_metric(Better::More);
    let people = vec![
        person("ada", &[(METRIC_A, 1.0)]),
        person("bea", &[(METRIC_A, 1000.0)]),
    ];
    let rows = vec![
        main_row("ada", Some(IC_ROLE_ID)),
        main_row("bea", None),
        additional_row("bea", IC_ROLE_ID),
    ];
    let resolved = rules_by_role(&fill_rules(&formula, NoValue::Zero));
    let reports = score_assigned_roles(
        &[(IC_ROLE_ID, Some(&formula))],
        &for_roles(&people),
        &HashMap::new(),
        &rows,
        &HashSet::new(),
        &resolved,
    )
    .unwrap_or_else(|error| panic!("the rules are complete: {error}"));

    let report = &reports[0].report;
    assert_eq!(report.people.len(), 1);
    assert_eq!(score_of(report, "ada"), 100, "bea is not in the scale");
    assert!(!peers_of(&rows, IC_ROLE_ID).contains("bea"));
}

fn ic_reports() -> Vec<(Uuid, super::calculate::Report)> {
    let people = vec![person("ada", &[(METRIC_A, 1.0)])];

    vec![(
        IC_ROLE_ID,
        score(&one_metric(Better::More), &people, &[], &HashSet::new()),
    )]
}

#[test]
fn a_main_role_without_a_formula_is_not_scored_even_with_an_ic_report() {
    let designer = Uuid::now_v7();
    let viewed = ic_reports();
    let live = HashSet::from([IC_ROLE_ID, designer]);
    let rows = vec![
        main_row("ada", Some(designer)),
        additional_row("ada", IC_ROLE_ID),
    ];

    let main = select_report(&viewed, &rows, Some("ada"), None, &live);
    let additional = select_report(&viewed, &rows, Some("ada"), Some(IC_ROLE_ID), &live);

    assert_eq!(main, ReportChoice::NotScored);
    assert_eq!(
        additional,
        ReportChoice::Found {
            role: IC_ROLE_ID,
            report: &viewed[0].1,
        }
    );
}

#[test]
fn a_person_without_a_main_role_is_not_scored() {
    let viewed = ic_reports();
    let live = HashSet::from([IC_ROLE_ID]);
    let cleared = vec![main_row("ada", None), additional_row("ada", IC_ROLE_ID)];

    let without_a_role = select_report(&viewed, &cleared, Some("ada"), None, &live);
    let without_a_row = select_report(&viewed, &[], Some("bea"), None, &live);

    assert_eq!(without_a_role, ReportChoice::NotScored);
    assert_eq!(without_a_row, ReportChoice::NotScored);
}

#[test]
fn a_live_role_without_a_report_is_not_scored() {
    let designer = Uuid::now_v7();
    let viewed = ic_reports();
    let live = HashSet::from([IC_ROLE_ID, designer]);
    let rows = vec![main_row("ada", Some(designer))];

    let listed = select_report(&viewed, &rows, None, Some(designer), &live);
    let profile = select_report(&viewed, &rows, Some("ada"), Some(designer), &live);

    assert_eq!(listed, ReportChoice::NotScored);
    assert_eq!(profile, ReportChoice::NotScored);
}

#[test]
fn an_unknown_role_is_missing() {
    let unknown = Uuid::now_v7();
    let viewed = ic_reports();
    let live = HashSet::from([IC_ROLE_ID]);
    let rows = vec![main_row("ada", Some(IC_ROLE_ID))];

    let listed = select_report(&viewed, &rows, None, Some(unknown), &live);
    let profile = select_report(&viewed, &rows, Some("ada"), Some(unknown), &live);

    assert_eq!(listed, ReportChoice::UnknownRole);
    assert_eq!(profile, ReportChoice::UnknownRole);
}

#[test]
fn a_missing_metric_counts_as_percentile_0_at_full_weight() {
    let now = vec![
        person("ada", &[(METRIC_A, 10.0)]),
        person("bea", &[(METRIC_A, 20.0), (METRIC_B, 30.0)]),
    ];
    let report = score(&two_metrics(), &now, &[], &HashSet::new());

    assert_eq!(score_of(&report, "ada"), 13, "{:?}", report.people[0]);
    assert_eq!(score_of(&report, "bea"), 75);
    let ada = &report.people[0].pillars[0].metrics;
    assert_eq!(ada[1].raw, Some(0.0), "{ada:?}");
    assert_eq!(ada[1].percentile.to_bits(), 0.0_f64.to_bits());
    assert_eq!(ada[1].weight, 50);
    assert_eq!(ada[1].share, Some(50.0));
    assert_eq!(report.people[0].pillars[0].points, 13);

    let dropped = must_score(
        &two_metrics(),
        &now,
        &[],
        &HashSet::new(),
        &fill_rules(&two_metrics(), NoValue::NotApplicable),
    );
    let ada = &dropped.people[0].pillars[0].metrics;
    assert!(ada[1].raw.is_none(), "{ada:?}");
    assert!(!ada[1].applicable);
    assert!(ada[1].share.is_none());
    assert_eq!(ada[0].share, Some(100.0));
}

#[test]
fn a_metric_nobody_has_stays_at_0_and_keeps_its_weight() {
    let now = vec![
        person("ada", &[(METRIC_A, 10.0)]),
        person("bea", &[(METRIC_A, 20.0)]),
    ];
    let report = score(&two_metrics(), &now, &[], &HashSet::new());

    assert_eq!(score_of(&report, "ada"), 13);
    assert_eq!(score_of(&report, "bea"), 38);
    for person in &report.people {
        let missing = &person.pillars[0].metrics[1];
        assert_eq!(missing.raw, Some(0.0), "{person:?}");
        assert_eq!(missing.median, Some(0.0), "{person:?}");
        assert_eq!(missing.weight, 50);
        assert_eq!(missing.share, Some(50.0));
    }

    let dropped = must_score(
        &two_metrics(),
        &now,
        &[],
        &HashSet::new(),
        &fill_rules(&two_metrics(), NoValue::NotApplicable),
    );
    for person in &dropped.people {
        let missing = &person.pillars[0].metrics[1];
        assert!(missing.raw.is_none(), "{person:?}");
        assert!(missing.share.is_none(), "{person:?}");
        assert_eq!(person.pillars[0].metrics[0].share, Some(100.0));
    }
}

#[test]
fn an_empty_pillar_scores_0_and_keeps_its_weight() {
    let formula = formula_of(vec![
        pillar(
            PILLAR_A,
            50,
            vec![metric(METRIC_A, "git.merged", Better::More, 100)],
        ),
        pillar(
            PILLAR_B,
            50,
            vec![metric(METRIC_B, "git.reviews", Better::More, 100)],
        ),
    ]);
    let now = vec![
        person("ada", &[(METRIC_A, 1.0)]),
        person("bea", &[(METRIC_A, 2.0)]),
    ];
    let report = score(&formula, &now, &[], &HashSet::new());

    assert_eq!(score_of(&report, "ada"), 13);
    let ada = report.people.iter().find(|person| person.id == "ada");
    let Some(ada) = ada else {
        panic!("ada is scored");
    };
    assert_eq!(ada.pillars.len(), 2);
    assert_eq!(ada.pillars[0].weight, 50);
    assert_eq!(ada.pillars[1].weight, 50);
    assert_eq!(ada.pillars[1].points, 0);
    assert_eq!(
        ada.pillars[0].points + ada.pillars[1].points,
        ada.score.unwrap_or(0)
    );

    let dropped = must_score(
        &formula,
        &now,
        &[],
        &HashSet::new(),
        &fill_rules(&formula, NoValue::NotApplicable),
    );
    let Some(ada) = dropped.people.iter().find(|person| person.id == "ada") else {
        panic!("ada is scored");
    };
    assert!(!ada.pillars[1].applicable, "{ada:?}");
    assert!(ada.pillars[1].share.is_none());
    assert_eq!(ada.pillars[1].points, 0);
    assert!(ada.pillars[1].band.is_none());
    assert_eq!(ada.pillars[0].share, Some(100.0));
    assert_eq!(ada.score, Some(25));
}

#[test]
fn a_person_with_no_values_scores_0_under_the_default_formula() {
    let formula = default_formula();
    let first = formula.pillars[0].metrics[0].id.clone();
    let second = formula.pillars[0].metrics[1].id.clone();
    let now = vec![
        person("none", &[]),
        person("one", &[(&first, 5.0)]),
        person("two", &[(&first, 5.0), (&second, 5.0)]),
    ];
    let report = must_score(
        &formula,
        &now,
        &[],
        &HashSet::new(),
        &default_rules(&formula),
    );

    assert_eq!(report.scored, 3);
    assert!(!report.people.iter().any(|person| person.no_data));
    let none = report.people.iter().find(|person| person.id == "none");
    let Some(none) = none else {
        panic!("none is scored");
    };
    let stale = none
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.metrics)
        .find(|metric| metric.label == "Stale in progress");
    let Some(stale) = stale else {
        panic!("stale is on the report: {none:?}");
    };
    assert_eq!(stale.raw, Some(0.0));
    assert_eq!(stale.percentile.to_bits(), 50.0_f64.to_bits());
    assert_eq!(none.score, Some(17), "{none:?}");
    assert!(score_of(&report, "one") > 17);
    assert!(score_of(&report, "two") > 0);
}

#[test]
fn a_missing_value_is_not_a_real_zero() {
    for better in [Better::More, Better::Less] {
        let formula = one_metric(better);
        let now = vec![
            person("zero", &[(METRIC_A, 0.0)]),
            person("gap", &[]),
            person("high", &[(METRIC_A, 10.0)]),
        ];
        let same = score(&formula, &now, &[], &HashSet::new());
        let find = |report: &super::calculate::Report, id: &str| {
            report
                .people
                .iter()
                .position(|person| person.id == id)
                .unwrap_or_else(|| panic!("{id} for {better:?}"))
        };
        let zero = &same.people[find(&same, "zero")];
        let gap = &same.people[find(&same, "gap")];
        assert_eq!(gap.pillars[0].metrics[0].raw, Some(0.0), "{better:?}");
        assert_eq!(
            zero.pillars[0].metrics[0].percentile.to_bits(),
            gap.pillars[0].metrics[0].percentile.to_bits(),
            "{better:?}"
        );

        let distinct = must_score(
            &formula,
            &now,
            &[],
            &HashSet::new(),
            &fill_rules(&formula, NoValue::NotApplicable),
        );
        let zero = &distinct.people[find(&distinct, "zero")];
        let gap = &distinct.people[find(&distinct, "gap")];
        assert_eq!(zero.pillars[0].metrics[0].raw, Some(0.0), "{better:?}");
        assert!(gap.pillars[0].metrics[0].raw.is_none(), "{better:?}");
        assert!(gap.pillars[0].metrics[0].share.is_none(), "{better:?}");
        assert!(zero.pillars[0].metrics[0].applicable, "{better:?}");
        assert_ne!(zero.score, gap.score, "{better:?}");
    }
}

#[test]
fn the_median_ignores_people_with_no_value() {
    let now = vec![
        person("ada", &[(METRIC_A, 1.0)]),
        person("gap", &[]),
        person("cam", &[(METRIC_A, 5.0)]),
    ];
    let formula = one_metric(Better::More);
    let report = must_score(
        &formula,
        &now,
        &[],
        &HashSet::new(),
        &fill_rules(&formula, NoValue::NotApplicable),
    );
    let gap = report.people.iter().find(|person| person.id == "gap");
    let Some(gap) = gap else {
        panic!("gap is scored");
    };
    let median = gap.pillars[0].metrics[0].median;
    let Some(median) = median else {
        panic!("the two real values have a median: {gap:?}");
    };
    assert_eq!(median.to_bits(), 3.0_f64.to_bits());
}

#[test]
fn pillar_points_sum_to_the_score() {
    let formula = formula_of(vec![
        pillar(
            PILLAR_A,
            34,
            vec![metric(METRIC_A, "git.merged", Better::More, 100)],
        ),
        pillar(
            PILLAR_B,
            66,
            vec![metric(METRIC_B, "git.reviews", Better::More, 100)],
        ),
    ]);
    let now = vec![
        person("ada", &[(METRIC_A, 1.0), (METRIC_B, 4.0)]),
        person("bea", &[(METRIC_A, 3.0), (METRIC_B, 2.0)]),
        person("cam", &[(METRIC_A, 8.0)]),
    ];
    let report = score(&formula, &now, &[], &HashSet::new());

    for person in &report.people {
        let points: i32 = person.pillars.iter().map(|pillar| pillar.points).sum();
        assert_eq!(Some(points), person.score, "{}", person.id);
    }
}

#[test]
fn the_same_role_keeps_valid_from_and_a_return_opens_a_third_row() {
    let ic = ResolvedMain {
        person_id: "ada".to_owned(),
        role_id: Some(IC_ROLE_ID),
        source: Some(RoleSource::Rule),
    };
    let manager = ResolvedMain {
        person_id: "ada".to_owned(),
        role_id: Some(MANAGER_ROLE_ID),
        source: Some(RoleSource::Rule),
    };
    let first = day(2026, 1, 1);
    let later = day(2026, 3, 1);
    let rows = apply_main_resolution(&[], &ic, first, false);
    let kept = apply_main_resolution(&rows, &ic, later, false);
    assert_eq!(open_main(&kept, "ada").len(), 1);
    assert_eq!(open_main(&kept, "ada")[0].valid_from, None);

    let changed = apply_main_resolution(&kept, &manager, day(2026, 4, 1), false);
    assert_eq!(changed.len(), 2);
    assert_eq!(open_main(&changed, "ada")[0].role_id, Some(MANAGER_ROLE_ID));
    assert_eq!(
        open_main(&changed, "ada")[0].valid_from,
        Some(day(2026, 4, 1))
    );

    let returned = apply_main_resolution(&changed, &ic, day(2026, 5, 1), false);
    let mains: Vec<_> = returned
        .iter()
        .filter(|row| row.kind == RoleKind::Main)
        .collect();
    assert_eq!(mains.len(), 3, "A to B to A");
    assert_eq!(
        open_main(&returned, "ada")[0].valid_from,
        Some(day(2026, 5, 1))
    );
}

#[test]
fn a_removal_and_a_re_entry_use_the_calculation_date() {
    let ic = ResolvedMain {
        person_id: "ada".to_owned(),
        role_id: Some(IC_ROLE_ID),
        source: Some(RoleSource::Rule),
    };
    let gone = ResolvedMain {
        person_id: "ada".to_owned(),
        role_id: None,
        source: None,
    };
    let rows = apply_main_resolution(&[], &ic, day(2026, 1, 1), false);
    let removed = apply_main_resolution(&rows, &gone, day(2026, 6, 1), false);
    assert!(open_main(&removed, "ada").is_empty());
    assert_eq!(removed[0].valid_to, Some(day(2026, 6, 1)));

    let back = apply_main_resolution(&removed, &ic, day(2026, 7, 2), false);
    assert_eq!(open_main(&back, "ada")[0].valid_from, Some(day(2026, 7, 2)));

    let window = day(2026, 6, 1);
    assert!(!change_allowed(Some(day(2026, 6, 2)), window));
    assert!(change_allowed(Some(window), window));
    assert!(change_allowed(None, window));
}

#[test]
fn a_new_role_inside_the_window_has_no_previous_score() {
    let formula = one_metric(Better::More);
    let now = vec![
        person("ada", &[(METRIC_A, 3.0)]),
        person("bea", &[(METRIC_A, 1.0)]),
    ];
    let prior = vec![
        person("ada", &[(METRIC_A, 1.0)]),
        person("bea", &[(METRIC_A, 1.0)]),
    ];
    let mut fresh = HashSet::new();
    fresh.insert("ada".to_owned());
    let report = score(&formula, &now, &prior, &fresh);
    let ada = report.people.iter().find(|person| person.id == "ada");
    let bea = report.people.iter().find(|person| person.id == "bea");
    let (Some(ada), Some(bea)) = (ada, bea) else {
        panic!("both people are scored");
    };
    assert!(ada.change.is_none(), "{ada:?}");
    assert!(bea.change.is_some(), "{bea:?}");
}

#[test]
fn the_change_parts_sum_to_the_total() {
    let formula = one_metric(Better::More);
    let now = vec![
        person("ada", &[(METRIC_A, 15.0)]),
        person("bea", &[(METRIC_A, 10.0)]),
        person("cam", &[(METRIC_A, 20.0)]),
        person("dee", &[(METRIC_A, 100.0)]),
    ];
    let prior = vec![
        person("ada", &[(METRIC_A, 15.0)]),
        person("bea", &[(METRIC_A, 12.0)]),
        person("cam", &[(METRIC_A, 14.0)]),
        person("dee", &[(METRIC_A, 16.0)]),
    ];
    let steady = score(&formula, &now, &prior, &HashSet::new());
    let ada = steady
        .people
        .iter()
        .find(|person| person.id == "ada")
        .and_then(|person| person.change.as_ref());
    let Some(ada) = ada else {
        panic!("ada has a change");
    };
    assert_eq!(
        ada.from_this_person.unwrap_or(0) + ada.from_peers.unwrap_or(0),
        ada.total,
        "{ada:?}"
    );

    let moved_now = vec![
        person("ada", &[(METRIC_A, 30.0)]),
        person("bea", &[(METRIC_A, 10.0)]),
        person("cam", &[(METRIC_A, 20.0)]),
        person("dee", &[(METRIC_A, 40.0)]),
    ];
    let still = vec![
        person("ada", &[(METRIC_A, 10.0)]),
        person("bea", &[(METRIC_A, 10.0)]),
        person("cam", &[(METRIC_A, 20.0)]),
        person("dee", &[(METRIC_A, 40.0)]),
    ];
    let moved = score(&formula, &moved_now, &still, &HashSet::new());
    for person in &moved.people {
        let Some(change) = &person.change else {
            panic!("{} has a change", person.id);
        };
        assert_eq!(
            change.from_this_person.unwrap_or(0) + change.from_peers.unwrap_or(0),
            change.total,
            "{} {change:?}",
            person.id
        );
    }
}

#[test]
fn a_hidden_peer_hides_both_change_parts() {
    let formula = one_metric(Better::More);
    let mut now = Vec::new();
    let mut prior = Vec::new();
    for index in 0..3 {
        let id = format!("s{index}");
        now.push(person(&id, &[(METRIC_A, f64::from(index + 1))]));
        prior.push(person(&id, &[(METRIC_A, 1.0)]));
    }
    let report = score(&formula, &now, &prior, &HashSet::new());
    let visible = ["s0".to_owned(), "s1".to_owned()].into_iter().collect();
    let viewed = view_for(&report, &visible);
    let bee = viewed.people.iter().find(|person| person.id == "s1");
    let Some(change) = bee.and_then(|person| person.change.as_ref()) else {
        panic!("s1 has a change");
    };
    assert!(change.from_peers.is_none(), "{change:?}");
    assert!(change.from_this_person.is_none(), "{change:?}");
    assert_eq!(change.total, change.now - change.was);

    let mut prior_only = prior.clone();
    prior_only.push(person("gone", &[(METRIC_A, 50.0)]));
    let with_prior = score(&formula, &now, &prior_only, &HashSet::new());
    let all_current: HashSet<String> = now.iter().map(|person| person.id.clone()).collect();
    let hidden_prior = view_for(&with_prior, &all_current);
    let hidden = hidden_prior
        .people
        .iter()
        .find(|person| person.id == "s1")
        .and_then(|person| person.change.as_ref());
    let Some(hidden) = hidden else {
        panic!("s1 still has a change");
    };
    assert!(hidden.from_peers.is_none(), "{hidden:?}");
    assert!(hidden.from_this_person.is_none(), "{hidden:?}");
}

#[test]
fn a_viewer_sees_the_metric_median_of_the_whole_role() {
    let formula = one_metric(Better::More);
    let now = vec![
        person("ada", &[(METRIC_A, 1.0)]),
        person("hidden", &[(METRIC_A, 10.0)]),
        person("other", &[(METRIC_A, 20.0)]),
        person("bea", &[]),
    ];
    let report = must_score(
        &formula,
        &now,
        &[],
        &HashSet::new(),
        &fill_rules(&formula, NoValue::NotApplicable),
    );

    let visible = ["ada".to_owned(), "bea".to_owned()].into_iter().collect();
    let viewed = view_for(&report, &visible);

    for id in ["ada", "bea"] {
        let median = viewed
            .people
            .iter()
            .find(|person| person.id == id)
            .and_then(|person| person.pillars[0].metrics[0].median);
        assert_eq!(
            median.map(f64::to_bits),
            Some(10.0_f64.to_bits()),
            "{id} sees {median:?}"
        );
    }
}

#[test]
fn a_viewer_sees_the_score_median_and_count_of_the_whole_role() {
    let formula = one_metric(Better::More);
    let now = vec![
        person("ada", &[(METRIC_A, 1.0)]),
        person("bea", &[(METRIC_A, 2.0)]),
        person("hidden", &[(METRIC_A, 3.0)]),
        person("other", &[(METRIC_A, 4.0)]),
        person("last", &[(METRIC_A, 5.0)]),
    ];
    let report = score(&formula, &now, &[], &HashSet::new());

    let visible = ["ada".to_owned(), "bea".to_owned()].into_iter().collect();
    let viewed = view_for(&report, &visible);

    assert_eq!(viewed.people.len(), 2, "{viewed:?}");
    assert_eq!(viewed.scored, 5, "{viewed:?}");
    assert_eq!(viewed.median, Some(50), "{viewed:?}");
}

#[test]
fn deleting_a_role_closes_it_and_blocks_the_rule() {
    let on = day(2026, 8, 1);
    let rows = vec![
        main_row("ada", Some(IC_ROLE_ID)),
        additional_row("bea", IC_ROLE_ID),
        main_row("bea", Some(MANAGER_ROLE_ID)),
    ];
    let rule = rule(
        Some("job_title"),
        vec![case("eng", IC_ROLE_ID), case("lead", MANAGER_ROLE_ID)],
        Some(IC_ROLE_ID),
    );
    let (next, kept) = after_role_deleted(&rows, &rule, IC_ROLE_ID, on);

    assert!(kept.cases.iter().all(|case| case.role_id != IC_ROLE_ID));
    assert_eq!(kept.default_role_id, None);
    assert_eq!(open_main(&next, "ada")[0].role_id, None);
    assert_eq!(open_main(&next, "ada")[0].source, RoleSource::Admin);
    assert_eq!(open_main(&next, "ada")[0].valid_from, Some(on));
    assert!(next.iter().any(|row| {
        row.person_id == "bea" && row.kind == RoleKind::Additional && row.valid_to == Some(on)
    }));
    assert_eq!(open_main(&next, "bea")[0].role_id, Some(MANAGER_ROLE_ID));

    let people = vec![field("ada", Some("Engineer"))];
    let resolved = resolved_of(&people, &kept, &[admin("ada", None)]);
    assert_eq!(role_of(&resolved, "ada"), None);
    assert_eq!(resolved[0].source, Some(RoleSource::Admin));
}

#[test]
fn a_run_keeps_an_admin_choice_of_the_role_its_rule_gives() {
    let chosen = PersonRole {
        source: RoleSource::Admin,
        ..main_row("ada", Some(IC_ROLE_ID))
    };
    let by_default = ResolvedMain {
        person_id: "ada".to_owned(),
        role_id: Some(IC_ROLE_ID),
        source: Some(RoleSource::Default),
    };
    let default_ic = rule(None, vec![], Some(IC_ROLE_ID));

    let next = apply_run_resolutions(
        std::slice::from_ref(&chosen),
        &[by_default],
        &default_ic,
        day(2026, 7, 1),
        true,
    );

    assert_eq!(next, vec![chosen]);
}

#[test]
fn an_admin_choice_of_the_rule_role_becomes_admin() {
    let by_rule = ResolvedMain {
        person_id: "ada".to_owned(),
        role_id: Some(IC_ROLE_ID),
        source: Some(RoleSource::Rule),
    };
    let by_admin = ResolvedMain {
        source: Some(RoleSource::Admin),
        ..by_rule.clone()
    };
    let rows = apply_main_resolution(&[], &by_rule, day(2026, 1, 1), false);

    let chosen = apply_main_resolution(&rows, &by_admin, day(2026, 2, 1), false);

    assert_eq!(chosen.len(), 1);
    assert_eq!(chosen[0].id, rows[0].id);
    assert_eq!(chosen[0].source, RoleSource::Admin);
    assert_eq!(chosen[0].valid_from, None);

    let lead = rule(Some("job_title"), vec![case("lead", MANAGER_ROLE_ID)], None);
    let fields = HashMap::from([("ada".to_owned(), "Lead".to_owned())]);
    let run = run_with(&lead, &chosen, &[person("ada", &[])], &[], &fields, true);

    let open = open_main(&run.assignments, "ada");
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].role_id, Some(IC_ROLE_ID));
    assert_eq!(open[0].source, RoleSource::Admin);
}

#[test]
fn a_field_rule_gives_the_matching_role_with_the_rule_as_source() {
    let lead = rule(Some("job_title"), vec![case("lead", MANAGER_ROLE_ID)], None);
    let fields = HashMap::from([("ada".to_owned(), "Lead".to_owned())]);

    let run = run_with(&lead, &[], &[person("ada", &[])], &[], &fields, true);

    let open = open_main(&run.assignments, "ada");
    assert_eq!(open.len(), 1, "{:?}", run.assignments);
    assert_eq!(open[0].role_id, Some(MANAGER_ROLE_ID));
    assert_eq!(open[0].source, RoleSource::Rule);
}

#[test]
fn a_resolution_whose_case_left_the_rule_before_the_run_applies_is_skipped() {
    let rows = vec![main_row("ada", Some(IC_ROLE_ID))];
    let by_old_rule = ResolvedMain {
        person_id: "ada".to_owned(),
        role_id: Some(MANAGER_ROLE_ID),
        source: Some(RoleSource::Rule),
    };
    let current = rule(Some("job_title"), vec![case("lead", IC_ROLE_ID)], None);

    let next = apply_run_resolutions(&rows, &[by_old_rule], &current, day(2026, 7, 1), true);

    assert_eq!(next, rows);
}

fn given(person: &str, role: Option<Uuid>, source: RoleSource) -> ResolvedMain {
    ResolvedMain {
        person_id: person.to_owned(),
        role_id: role,
        source: Some(source),
    }
}

fn no_main(person: &str) -> ResolvedMain {
    ResolvedMain {
        person_id: person.to_owned(),
        role_id: None,
        source: None,
    }
}

fn row_line(row: &PersonRole) -> String {
    let role = match row.role_id {
        Some(IC_ROLE_ID) => "ic",
        Some(MANAGER_ROLE_ID) => "manager",
        Some(_) => "other",
        None => "none",
    };
    let date = |date: Option<NaiveDate>| date.map_or_else(|| "-".to_owned(), |day| day.to_string());

    format!(
        "{} {:?} {role} {:?} {}..{}",
        row.person_id,
        row.kind,
        row.source,
        date(row.valid_from),
        date(row.valid_to)
    )
}

#[test]
fn a_run_over_several_people_changes_only_the_rows_its_rule_gives() {
    let on = day(2026, 7, 1);
    let lead_or_ic = rule(
        Some("job_title"),
        vec![case("lead", MANAGER_ROLE_ID)],
        Some(IC_ROLE_ID),
    );
    let existing = vec![
        main_row("ada", Some(IC_ROLE_ID)),
        additional_row("ada", MANAGER_ROLE_ID),
        PersonRole {
            source: RoleSource::Admin,
            ..main_row("bea", Some(IC_ROLE_ID))
        },
        PersonRole {
            valid_to: Some(day(2026, 3, 1)),
            ..main_row("cy", Some(IC_ROLE_ID))
        },
        PersonRole {
            source: RoleSource::Default,
            ..main_row("dee", Some(MANAGER_ROLE_ID))
        },
        main_row("gus", Some(IC_ROLE_ID)),
    ];
    let resolved = [
        given("ada", Some(MANAGER_ROLE_ID), RoleSource::Rule),
        given("bea", Some(MANAGER_ROLE_ID), RoleSource::Rule),
        given("cy", Some(IC_ROLE_ID), RoleSource::Default),
        given("dee", Some(MANAGER_ROLE_ID), RoleSource::Rule),
        no_main("eve"),
        given("fay", Some(IC_ROLE_ID), RoleSource::Default),
        no_main("gus"),
        given("ada", Some(IC_ROLE_ID), RoleSource::Default),
    ];

    let next = apply_run_resolutions(&existing, &resolved, &lead_or_ic, on, false);

    let lines: Vec<String> = next.iter().map(row_line).collect();
    assert_eq!(
        lines,
        [
            "ada Main ic Rule -..2026-07-01",
            "ada Additional manager Admin -..-",
            "bea Main ic Admin -..-",
            "cy Main ic Rule -..2026-03-01",
            "dee Main manager Rule -..-",
            "gus Main ic Rule -..2026-07-01",
            "ada Main manager Rule 2026-07-01..2026-07-01",
            "cy Main ic Default 2026-07-01..-",
            "fay Main ic Default -..-",
            "ada Main ic Default 2026-07-01..-",
        ]
    );
    let kept: Vec<Uuid> = next.iter().take(existing.len()).map(|row| row.id).collect();
    let before: Vec<Uuid> = existing.iter().map(|row| row.id).collect();
    assert_eq!(kept, before);
}

#[test]
fn a_run_over_the_open_rows_gives_the_rows_of_a_run_over_the_full_history() {
    let on = day(2026, 7, 1);
    let lead_or_ic = rule(
        Some("job_title"),
        vec![case("lead", MANAGER_ROLE_ID)],
        Some(IC_ROLE_ID),
    );
    let closed = |row: PersonRole| PersonRole {
        valid_to: Some(day(2026, 3, 1)),
        ..row
    };
    let admin_history = vec![
        closed(main_row("ada", Some(MANAGER_ROLE_ID))),
        main_row("ada", Some(IC_ROLE_ID)),
        closed(additional_row("ada", MANAGER_ROLE_ID)),
        closed(main_row("bea", Some(IC_ROLE_ID))),
        main_row("bea", Some(MANAGER_ROLE_ID)),
        additional_row("bea", IC_ROLE_ID),
    ];
    let resolved = [
        given("ada", Some(MANAGER_ROLE_ID), RoleSource::Rule),
        given("bea", Some(IC_ROLE_ID), RoleSource::Default),
        given("cy", Some(IC_ROLE_ID), RoleSource::Default),
        given("dee", Some(IC_ROLE_ID), RoleSource::Default),
    ];

    for run_published in [false, true] {
        let mut history = admin_history.clone();
        if run_published {
            history.push(closed(main_row("cy", Some(MANAGER_ROLE_ID))));
        }
        let closed_before: HashSet<Uuid> = history
            .iter()
            .filter(|row| row.valid_to.is_some())
            .map(|row| row.id)
            .collect();
        let open: Vec<PersonRole> = history
            .iter()
            .filter(|row| row.valid_to.is_none())
            .cloned()
            .collect();
        let lines = |rows: &[PersonRole]| -> Vec<String> {
            rows.iter()
                .filter(|row| !closed_before.contains(&row.id))
                .map(row_line)
                .collect()
        };

        let over_all = apply_run_resolutions(&history, &resolved, &lead_or_ic, on, run_published);
        let over_open = apply_run_resolutions(&open, &resolved, &lead_or_ic, on, run_published);

        assert_eq!(
            lines(&over_open),
            lines(&over_all),
            "run_published: {run_published}"
        );
        assert_eq!(lines(&over_open).len(), 7, "{:?}", lines(&over_open));
    }
}

#[test]
fn before_the_first_run_only_the_full_history_dates_the_row_after_a_closed_main_row() {
    let on = day(2026, 7, 1);
    let ic_for_all = rule(None, vec![], Some(IC_ROLE_ID));
    let history = [PersonRole {
        valid_to: Some(day(2026, 3, 1)),
        ..main_row("cy", Some(MANAGER_ROLE_ID))
    }];
    let resolved = [given("cy", Some(IC_ROLE_ID), RoleSource::Default)];

    let over_all = apply_run_resolutions(&history, &resolved, &ic_for_all, on, false);
    let over_open = apply_run_resolutions(&[], &resolved, &ic_for_all, on, false);

    assert_eq!(open_main(&over_all, "cy")[0].valid_from, Some(on));
    assert_eq!(open_main(&over_open, "cy")[0].valid_from, None);
}

#[test]
fn a_person_new_after_the_first_run_has_no_previous_score() {
    let ic_for_all = rule(None, vec![], Some(IC_ROLE_ID));
    let existing = [main_row("bea", Some(IC_ROLE_ID))];
    let now = [
        person("ada", &[(METRIC_A, 3.0)]),
        person("bea", &[(METRIC_A, 1.0)]),
    ];
    let prior = [
        person("ada", &[(METRIC_A, 1.0)]),
        person("bea", &[(METRIC_A, 1.0)]),
    ];

    let run = run_with(&ic_for_all, &existing, &now, &prior, &HashMap::new(), true);

    assert_eq!(
        open_main(&run.assignments, "ada")[0].valid_from,
        Some(day(2026, 7, 1))
    );
    assert!(!has_change(&run, "ada"));
    assert!(has_change(&run, "bea"));
}

#[test]
fn a_main_row_before_the_first_run_keeps_the_previous_score() {
    let by_admin = ResolvedMain {
        person_id: "ada".to_owned(),
        role_id: Some(IC_ROLE_ID),
        source: Some(RoleSource::Admin),
    };
    let ic_for_all = rule(None, vec![], Some(IC_ROLE_ID));
    let now = [
        person("ada", &[(METRIC_A, 3.0)]),
        person("bea", &[(METRIC_A, 1.0)]),
    ];
    let prior = [
        person("ada", &[(METRIC_A, 1.0)]),
        person("bea", &[(METRIC_A, 1.0)]),
    ];
    let rows = apply_main_resolution(&[], &by_admin, day(2026, 6, 15), false);

    let first = run_with(&ic_for_all, &rows, &now, &prior, &HashMap::new(), false);
    let second = run_with(
        &ic_for_all,
        &first.assignments,
        &now,
        &prior,
        &HashMap::new(),
        true,
    );

    assert_eq!(open_main(&rows, "ada")[0].valid_from, None);
    assert_eq!(open_main(&second.assignments, "ada")[0].valid_from, None);
    assert_eq!(open_main(&second.assignments, "bea")[0].valid_from, None);
    assert!(has_change(&first, "ada"));
    assert!(has_change(&second, "ada"));
    assert!(has_change(&second, "bea"));
}

#[test]
fn a_manager_formula_with_the_ic_entry_ids_leaves_ic_scores_unchanged() {
    let mut lead = manager_formula();
    lead.pillars[0].metrics[0].source = MetricSource::Builtin {
        metric_key: "people.one_on_ones".to_owned(),
    };
    let closed = lead.pillars[0].metrics[0].id.clone();
    let roster: Vec<RosterPerson> = ["ada", "bea", "cam", "dan"]
        .iter()
        .map(|id| RosterPerson {
            id: (*id).to_owned(),
            name: (*id).to_owned(),
        })
        .collect();
    let values = [
        raw("ada", "tasks.closed_task", 1.0),
        raw("bea", "tasks.closed_task", 2.0),
        raw("cam", "tasks.closed_task", 3.0),
        raw("dan", "tasks.closed_task", 4.0),
        raw("ada", "people.one_on_ones", 30.0),
        raw("bea", "people.one_on_ones", 20.0),
        raw("cam", "people.one_on_ones", 10.0),
        raw("dan", "people.one_on_ones", 40.0),
    ];
    let existing = [PersonRole {
        source: RoleSource::Admin,
        ..main_row("dan", Some(MANAGER_ROLE_ID))
    }];
    let ic = RoleInput {
        id: IC_ROLE_ID,
        name: "IC".to_owned(),
        formula: Some(default_formula()),
    };
    let manager = RoleInput {
        id: MANAGER_ROLE_ID,
        name: "Manager".to_owned(),
        formula: Some(lead),
    };

    let both = run_of(&[ic.clone(), manager], &roster, &values, &existing);
    let alone = run_of(&[ic], &roster, &values, &existing);

    assert_eq!(
        report_for(&both, IC_ROLE_ID),
        report_for(&alone, IC_ROLE_ID)
    );
    assert_eq!(
        raw_of(report_for(&both, MANAGER_ROLE_ID), "dan", &closed),
        Some(40.0)
    );
}

#[test]
fn the_run_roster_names_a_blank_name_by_its_id_and_lists_a_person_once() {
    let listed = [
        RosterPerson {
            id: "ada".to_owned(),
            name: "  ".to_owned(),
        },
        RosterPerson {
            id: "bea".to_owned(),
            name: " Bea ".to_owned(),
        },
        RosterPerson {
            id: "ada".to_owned(),
            name: "Ada".to_owned(),
        },
    ];

    let roster = roster_of(&listed);

    assert_eq!(
        roster,
        vec![
            RosterPerson {
                id: "ada".to_owned(),
                name: "ada".to_owned(),
            },
            RosterPerson {
                id: "bea".to_owned(),
                name: "Bea".to_owned(),
            },
        ]
    );
}

fn raw(person: &str, metric_key: &str, value: f64) -> RawValue {
    RawValue {
        person: person.to_owned(),
        key: source_key(&MetricSource::Builtin {
            metric_key: metric_key.to_owned(),
        }),
        value,
    }
}

fn run_of(
    roles: &[RoleInput],
    roster: &[RosterPerson],
    values: &[RawValue],
    existing: &[PersonRole],
) -> PreparedRun {
    let formulas: Vec<(Uuid, &Formula)> = roles
        .iter()
        .filter_map(|role| role.formula.as_ref().map(|formula| (role.id, formula)))
        .collect();
    let by_role = assemble_by_role(&formulas, roster, values, &[]);
    let resolved = stated_by_role(roles);

    let Ok(planned) = prepare_run(&RunBuild {
        from: day(2026, 6, 1),
        to: day(2026, 6, 30),
        compare_from: day(2026, 5, 1),
        compare_to: day(2026, 5, 31),
        roster,
        roster_by_role: &by_role,
        prior_by_role: &by_role,
        fields: &HashMap::new(),
        rule: &rule(None, vec![], Some(IC_ROLE_ID)),
        roles,
        existing,
        on: day(2026, 7, 1),
        run_published: false,
        rules: &resolved,
    }) else {
        panic!("the rule is valid");
    };
    planned.run
}

fn report_for(run: &PreparedRun, role: Uuid) -> &super::calculate::Report {
    let Some(found) = run.reports.iter().find(|item| item.role_id == role) else {
        panic!("{role} has a report");
    };
    &found.report
}

fn raw_of(report: &super::calculate::Report, person: &str, metric: &str) -> Option<f64> {
    let Some(entry) = report.people.iter().find(|entry| entry.id == person) else {
        panic!("{person} is scored");
    };
    entry
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.metrics)
        .find(|item| item.id == metric)
        .and_then(|item| item.raw)
}

fn for_roles(people: &[InputPerson]) -> HashMap<Uuid, Vec<InputPerson>> {
    HashMap::from([
        (IC_ROLE_ID, people.to_vec()),
        (MANAGER_ROLE_ID, people.to_vec()),
    ])
}

fn has_change(run: &PreparedRun, person: &str) -> bool {
    let Some(ic) = run.reports.iter().find(|role| role.role_id == IC_ROLE_ID) else {
        panic!("the IC role has a report");
    };
    let Some(entry) = ic.report.people.iter().find(|entry| entry.id == person) else {
        panic!("{person} is scored");
    };
    entry.change.is_some()
}

fn run_with(
    rule: &MainRoleRule,
    existing: &[PersonRole],
    now: &[InputPerson],
    prior: &[InputPerson],
    fields: &HashMap<String, String>,
    run_published: bool,
) -> PreparedRun {
    let roles = [
        RoleInput {
            id: IC_ROLE_ID,
            name: "IC".to_owned(),
            formula: Some(one_metric(Better::More)),
        },
        RoleInput {
            id: MANAGER_ROLE_ID,
            name: "Manager".to_owned(),
            formula: Some(one_metric(Better::More)),
        },
    ];
    let roster: Vec<RosterPerson> = now
        .iter()
        .map(|person| RosterPerson {
            id: person.id.clone(),
            name: person.name.clone(),
        })
        .collect();
    let resolved = stated_by_role(&roles);

    let Ok(planned) = prepare_run(&RunBuild {
        from: day(2026, 6, 1),
        to: day(2026, 6, 30),
        compare_from: day(2026, 5, 1),
        compare_to: day(2026, 5, 31),
        roster: &roster,
        roster_by_role: &for_roles(now),
        prior_by_role: &for_roles(prior),
        fields,
        rule,
        roles: &roles,
        existing,
        on: day(2026, 7, 1),
        run_published,
        rules: &resolved,
    }) else {
        panic!("the rule is valid");
    };
    planned.run
}

fn main_row(person: &str, role: Option<Uuid>) -> PersonRole {
    PersonRole {
        id: Uuid::now_v7(),
        person_id: person.to_owned(),
        role_id: role,
        kind: RoleKind::Main,
        source: if role.is_some() {
            RoleSource::Rule
        } else {
            RoleSource::Admin
        },
        valid_from: None,
        valid_to: None,
    }
}

fn additional_row(person: &str, role: Uuid) -> PersonRole {
    PersonRole {
        id: Uuid::now_v7(),
        person_id: person.to_owned(),
        role_id: Some(role),
        kind: RoleKind::Additional,
        source: RoleSource::Admin,
        valid_from: None,
        valid_to: None,
    }
}

#[path = "no_value_tests.rs"]
mod no_value_tests;

#[path = "source_presence_tests.rs"]
mod source_presence_tests;
