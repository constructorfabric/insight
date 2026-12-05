use std::collections::BTreeMap;

use serde_json::json;

use super::assemble::{RawValue, RosterPerson, assemble};
use super::calculate::{score, view_for};
use super::{
    Band, ContextMetric, ContextSource, Decomposition, Direction, Factor, FactorSource,
    InputPerson, Normalization, Pillar, ScoringConfig, ValueFormat,
};

fn person(id: &str, factors: &[(&str, f64)]) -> InputPerson {
    InputPerson {
        id: id.to_owned(),
        name: id.to_owned(),
        factors: factors
            .iter()
            .map(|(key, value)| ((*key).to_owned(), *value))
            .collect(),
        context: BTreeMap::new(),
    }
}

fn one_factor(min_peers: u32, winsor_high: u8) -> ScoringConfig {
    ScoringConfig {
        notes: String::new(),
        scoring_version: None,
        show_ranks: true,
        normalization: Normalization::OrgRelative,
        decomposition: Decomposition::Shapley,
        winsor_low: 0,
        winsor_high,
        min_factors: 1,
        min_peers,
        bands: vec![
            Band {
                id: "building".to_owned(),
                label: "Building".to_owned(),
                min: 0,
            },
            Band {
                id: "developing".to_owned(),
                label: "Developing".to_owned(),
                min: 30,
            },
            Band {
                id: "solid".to_owned(),
                label: "Solid".to_owned(),
                min: 50,
            },
            Band {
                id: "strong".to_owned(),
                label: "Strong".to_owned(),
                min: 70,
            },
        ],
        pillars: vec![Pillar {
            id: "only".to_owned(),
            label: "Only".to_owned(),
            weight: 100,
            factors: vec![Factor {
                id: "value".to_owned(),
                label: "Value".to_owned(),
                source: FactorSource::Builtin {
                    metric_key: "git.commits".to_owned(),
                },
                direction: Direction::HigherIsBetter,
                weight: 100,
                unit: None,
            }],
        }],
        context: Vec::new(),
    }
}

#[test]
fn the_default_config_is_saved_as_written() {
    let config = super::default_config();
    let weights: u32 = config
        .pillars
        .iter()
        .map(|pillar| u32::from(pillar.weight))
        .sum();

    assert_eq!(weights, 100, "pillar weights sum to 100");
    assert_eq!(
        config
            .pillars
            .iter()
            .map(|pillar| pillar.id.as_str())
            .collect::<Vec<_>>(),
        ["delivery", "quality", "engagement"]
    );
    assert!(super::ScoringConfig::parse(serde_json::to_value(&config).unwrap_or_default()).is_ok());
}

#[test]
fn the_default_config_weighs_its_pillars_equally() {
    let config = super::default_config();
    let weights: Vec<u16> = config.pillars.iter().map(|pillar| pillar.weight).collect();

    assert_eq!(weights, [34, 33, 33]);
}

#[test]
fn the_default_config_scores_the_engineer_metrics() {
    let config = super::default_config();
    let factors: Vec<(&str, &str, Direction, u16)> = config
        .pillars
        .iter()
        .flat_map(|pillar| {
            pillar.factors.iter().map(move |factor| {
                let FactorSource::Builtin { metric_key } = &factor.source else {
                    panic!("{} is a built-in metric", factor.id);
                };
                (
                    pillar.id.as_str(),
                    metric_key.as_str(),
                    factor.direction,
                    factor.weight,
                )
            })
        })
        .collect();

    assert_eq!(
        factors,
        [
            (
                "delivery",
                "tasks.closed_task",
                Direction::HigherIsBetter,
                34
            ),
            (
                "delivery",
                "tasks.bugs_fixed",
                Direction::HigherIsBetter,
                33
            ),
            (
                "delivery",
                "git.default_branch_prs_merged",
                Direction::HigherIsBetter,
                33
            ),
            (
                "quality",
                "git.default_branch_merge_rate",
                Direction::HigherIsBetter,
                25
            ),
            (
                "quality",
                "tasks.stale_in_progress",
                Direction::LowerIsBetter,
                25
            ),
            ("quality", "tasks.reopen_rate", Direction::LowerIsBetter, 50),
            (
                "engagement",
                "git.reviews_performed",
                Direction::HigherIsBetter,
                40
            ),
            (
                "engagement",
                "git.pr_comments_on_others",
                Direction::HigherIsBetter,
                50
            ),
            (
                "engagement",
                "tasks.logged_hours",
                Direction::HigherIsBetter,
                5
            ),
            ("engagement", "ai.active_days", Direction::HigherIsBetter, 5),
        ]
    );
}

#[test]
fn a_config_rejects_weights_that_do_not_sum_to_100() {
    let mut config = one_factor(2, 100);
    config.pillars[0].weight = 40;
    let value = serde_json::to_value(config).unwrap_or_default();

    let Err(error) = ScoringConfig::parse(value) else {
        panic!("the config should be refused");
    };

    assert!(
        error.to_string().contains("pillar weights"),
        "should name the weights: {error}"
    );
}

#[test]
fn a_missing_factor_is_not_stored_as_zero() {
    let config = one_factor(2, 100);
    let roster = vec![
        RosterPerson {
            id: "a".to_owned(),
            name: "Ada".to_owned(),
        },
        RosterPerson {
            id: "b".to_owned(),
            name: "  ".to_owned(),
        },
    ];
    let values = vec![RawValue {
        person: "a".to_owned(),
        key: "builtin:git.commits".to_owned(),
        value: 4.0,
    }];

    let people = assemble(&config, &roster, &values);

    assert_eq!(people[0].factors.get("value"), Some(&4.0));
    assert!(
        !people[1].factors.contains_key("value"),
        "a gap stays a gap"
    );
    assert_eq!(people[1].name, "b");
}

#[test]
fn a_personal_metric_is_a_factor() {
    let mut config = one_factor(2, 100);
    config.pillars[0].factors[0].source = FactorSource::Personal {
        metric_id: "lines".to_owned(),
    };
    let roster = vec![RosterPerson {
        id: "a".to_owned(),
        name: "Ada".to_owned(),
    }];
    let values = vec![RawValue {
        person: "a".to_owned(),
        key: "personal:lines".to_owned(),
        value: 12.0,
    }];

    let people = assemble(&config, &roster, &values);

    assert_eq!(people[0].factors.get("value"), Some(&12.0));
}

#[test]
fn the_default_config_shows_no_context_metric() {
    assert!(super::default_config().context.is_empty());
}

#[test]
fn the_default_config_labels_percent_factors_with_a_percent_sign() {
    let config = super::default_config();
    let units: BTreeMap<&str, Option<&str>> = config
        .pillars
        .iter()
        .flat_map(|pillar| &pillar.factors)
        .map(|factor| (factor.id.as_str(), factor.unit.as_deref()))
        .collect();

    for id in ["merge_rate", "reopened"] {
        assert_eq!(units.get(id), Some(&Some("%")), "{id}");
    }
}

#[test]
fn the_default_config_is_scoring_version_2_0() {
    let config = super::default_config();

    assert_eq!(config.scoring_version.as_deref(), Some("2.0"));
    assert_eq!(config.label(), "2.0");
}

#[test]
fn a_scoring_version_is_trimmed() {
    let mut config = one_factor(2, 100);
    config.scoring_version = Some("  2.1 ".to_owned());

    let Ok(parsed) = ScoringConfig::parse(serde_json::to_value(config).unwrap_or_default()) else {
        panic!("the config should be accepted");
    };

    assert_eq!(parsed.scoring_version.as_deref(), Some("2.1"));
}

#[test]
fn a_blank_scoring_version_is_refused() {
    let mut config = one_factor(2, 100);
    config.scoring_version = Some("   ".to_owned());

    let Err(error) = ScoringConfig::parse(serde_json::to_value(config).unwrap_or_default()) else {
        panic!("the config should be refused");
    };

    assert!(error.to_string().contains("scoring_version"), "{error}");
}

#[test]
fn a_scoring_version_over_24_characters_is_refused() {
    let mut config = one_factor(2, 100);
    config.scoring_version = Some("v".repeat(25));

    let Err(error) = ScoringConfig::parse(serde_json::to_value(config).unwrap_or_default()) else {
        panic!("the config should be refused");
    };

    assert!(error.to_string().contains("scoring_version"), "{error}");
}

#[test]
fn a_config_without_a_scoring_version_still_parses() {
    let mut value = serde_json::to_value(one_factor(2, 100)).unwrap_or_default();
    if let Some(object) = value.as_object_mut() {
        object.remove("scoring_version");
    }

    let Ok(parsed) = ScoringConfig::parse(value) else {
        panic!("an older config should still parse");
    };

    assert_eq!(parsed.scoring_version, None);
    assert_eq!(parsed.label(), "1.0");
}

fn two_people() -> Vec<InputPerson> {
    vec![
        person("a", &[("value", 1.0)]),
        person("b", &[("value", 2.0)]),
    ]
}

#[test]
fn a_report_carries_the_scoring_version_and_the_clip_limits() {
    let mut config = one_factor(2, 90);
    config.scoring_version = Some("2.0".to_owned());

    let report = score(&config, &two_people(), &[]);

    assert_eq!(report.scoring_version, "2.0");
    assert_eq!(report.winsor_low, Some(0));
    assert_eq!(report.winsor_high, Some(90));
}

#[test]
fn a_factor_score_carries_its_weight_and_direction() {
    let config = one_factor(2, 100);

    let report = score(&config, &two_people(), &[]);

    let factor = &report.people[0].pillars[0].factors[0];
    assert_eq!(factor.weight, Some(100));
    assert_eq!(factor.direction, Some(Direction::HigherIsBetter));
}

#[test]
fn a_stored_report_without_the_new_fields_still_reads() {
    let report = score(&one_factor(2, 100), &two_people(), &[]);
    let mut value = serde_json::to_value(&report).unwrap_or_default();
    if let Some(object) = value.as_object_mut() {
        object.remove("scoring_version");
        object.remove("winsor_low");
        object.remove("winsor_high");
    }
    if let Some(factor) = value["people"][0]["pillars"][0]["factors"][0].as_object_mut() {
        factor.remove("weight");
        factor.remove("direction");
    }

    let Ok(read) = serde_json::from_value::<super::calculate::Report>(value) else {
        panic!("an older run should still read");
    };

    assert_eq!(read.scoring_version, "1.0");
    assert_eq!(read.winsor_low, None);
    assert_eq!(read.people[0].pillars[0].factors[0].weight, None);
    assert_eq!(read.people[0].pillars[0].factors[0].direction, None);
}

#[test]
fn a_context_ratio_stays_out_of_the_factors() {
    let mut config = one_factor(2, 100);
    config.context.push(ContextMetric {
        id: "ai_leverage".to_owned(),
        label: "AI leverage".to_owned(),
        description: "Share of assisted pull requests.".to_owned(),
        format: ValueFormat::Percent,
        source: ContextSource::Ratio {
            numerator: FactorSource::Builtin {
                metric_key: "ai.prs_with_assistant".to_owned(),
            },
            denominator: FactorSource::Builtin {
                metric_key: "ai.prs_total".to_owned(),
            },
        },
    });
    let roster = vec![RosterPerson {
        id: "a".to_owned(),
        name: "Ada".to_owned(),
    }];
    let values = vec![
        RawValue {
            person: "a".to_owned(),
            key: "builtin:git.commits".to_owned(),
            value: 3.0,
        },
        RawValue {
            person: "a".to_owned(),
            key: "builtin:ai.prs_with_assistant".to_owned(),
            value: 1.0,
        },
        RawValue {
            person: "a".to_owned(),
            key: "builtin:ai.prs_total".to_owned(),
            value: 4.0,
        },
    ];

    let people = assemble(&config, &roster, &values);

    assert_eq!(people[0].context.get("ai_leverage"), Some(&25.0));
    assert!(!people[0].factors.contains_key("ai_leverage"));
}

#[test]
fn someone_below_the_sample_floor_is_not_ranked() {
    let config = one_factor(2, 100);
    let now = vec![
        person("a", &[("value", 10.0)]),
        person("b", &[("value", 30.0)]),
        person("thin", &[]),
    ];

    let report = score(&config, &now, &[]);
    let thin = report
        .people
        .iter()
        .find(|item| item.id == "thin")
        .unwrap_or_else(|| panic!("thin is listed"));

    assert!(!thin.scored, "a person with no factor is not scored");
    assert!(thin.rank.is_none());
    assert_eq!(report.scored, 2);
    assert!(report.median.is_some());
}

#[test]
fn an_outlier_does_not_outrank_the_next_person_once_winsorized() {
    let config = one_factor(2, 50);
    let now = vec![
        person("a", &[("value", 1.0)]),
        person("b", &[("value", 2.0)]),
        person("c", &[("value", 3.0)]),
        person("d", &[("value", 4.0)]),
        person("outlier", &[("value", 1000.0)]),
    ];

    let report = score(&config, &now, &[]);
    let score_of = |id: &str| {
        report
            .people
            .iter()
            .find(|item| item.id == id)
            .and_then(|item| item.score)
            .unwrap_or_else(|| panic!("{id} is scored"))
    };

    assert_eq!(
        score_of("outlier"),
        score_of("d"),
        "winsor ties the extreme with the next value"
    );
}

#[test]
fn shapley_parts_sum_to_the_total_when_only_the_team_moves() {
    let config = one_factor(2, 100);
    let now = vec![
        person("a", &[("value", 15.0)]),
        person("b", &[("value", 10.0)]),
        person("c", &[("value", 20.0)]),
        person("d", &[("value", 100.0)]),
    ];
    let prior = vec![
        person("a", &[("value", 15.0)]),
        person("b", &[("value", 12.0)]),
        person("c", &[("value", 14.0)]),
        person("d", &[("value", 16.0)]),
    ];

    let report = score(&config, &now, &prior);
    let change = report
        .people
        .iter()
        .find(|item| item.id == "a")
        .and_then(|item| item.change.as_ref())
        .unwrap_or_else(|| panic!("a has a change"));

    assert_eq!(change.from_you, Some(0), "a did not move: {change:?}");
    assert_eq!(
        change.from_you.unwrap_or(0) + change.from_team.unwrap_or(0),
        change.total,
        "{change:?}"
    );
}

#[test]
fn shapley_parts_sum_to_the_total_when_one_person_moves() {
    let config = one_factor(2, 100);
    let now = vec![
        person("a", &[("value", 30.0)]),
        person("b", &[("value", 10.0)]),
        person("c", &[("value", 20.0)]),
        person("d", &[("value", 40.0)]),
    ];
    let prior = vec![
        person("a", &[("value", 10.0)]),
        person("b", &[("value", 10.0)]),
        person("c", &[("value", 20.0)]),
        person("d", &[("value", 40.0)]),
    ];

    let report = score(&config, &now, &prior);
    for item in &report.people {
        let Some(change) = &item.change else {
            continue;
        };
        assert_eq!(
            change.from_you.unwrap_or(0) + change.from_team.unwrap_or(0),
            change.total,
            "{} {change:?}",
            item.id
        );
    }
    let ada = report
        .people
        .iter()
        .find(|item| item.id == "a")
        .and_then(|item| item.change.as_ref())
        .unwrap_or_else(|| panic!("a changed"));
    assert_ne!(ada.from_you, Some(0), "a moved: {ada:?}");
}

#[test]
fn a_lower_is_better_factor_ranks_the_smaller_value_higher() {
    let mut config = one_factor(2, 100);
    config.pillars[0].factors[0].direction = Direction::LowerIsBetter;
    let now = vec![
        person("low", &[("value", 1.0)]),
        person("high", &[("value", 9.0)]),
    ];

    let report = score(&config, &now, &[]);
    let rank = |id: &str| {
        report
            .people
            .iter()
            .find(|item| item.id == id)
            .and_then(|item| item.rank)
    };

    assert!(rank("low") < rank("high"), "{:?}", report.people);
}

#[test]
fn the_person_ahead_names_the_pillar_gap() {
    let config = one_factor(2, 100);
    let now = vec![
        person("low", &[("value", 1.0)]),
        person("high", &[("value", 9.0)]),
    ];

    let report = score(&config, &now, &[]);
    let behind = report
        .people
        .iter()
        .find(|item| item.id == "low")
        .and_then(|item| item.ahead.as_ref())
        .unwrap_or_else(|| panic!("low has someone ahead"));

    assert_eq!(behind.person_id, "high");
    assert!(behind.gap > 0);
    assert_eq!(behind.pillar_id, "only");
}

#[test]
fn unknown_config_fields_are_refused() {
    let Err(error) = ScoringConfig::parse(json!({"extra": true})) else {
        panic!("the config should be refused");
    };

    assert!(error.to_string().contains("not valid"), "{error}");
}

#[test]
fn a_band_starts_below_100() {
    for start in [100, 101, 255] {
        let mut config = one_factor(2, 100);
        config.bands[3].min = start;
        let Ok(encoded) = serde_json::to_value(&config) else {
            panic!("config encodes");
        };

        let Err(error) = ScoringConfig::parse(encoded) else {
            panic!("a band that starts at {start} should be refused");
        };

        assert!(
            error.to_string().contains("below 100"),
            "should name the bound: {error}"
        );
    }
}

#[test]
fn winsor_bounds_stay_inside_0_to_100_and_keep_a_span() {
    for (low, high) in [(0, 100), (5, 95), (0, 50)] {
        let mut config = one_factor(2, high);
        config.winsor_low = low;
        let Ok(encoded) = serde_json::to_value(&config) else {
            panic!("config encodes");
        };
        assert!(
            ScoringConfig::parse(encoded).is_ok(),
            "should accept: {low} {high}"
        );
    }
    for (low, high) in [(5, 101), (0, 255), (60, 100), (100, 100)] {
        let mut config = one_factor(2, high);
        config.winsor_low = low;
        let Ok(encoded) = serde_json::to_value(&config) else {
            panic!("config encodes");
        };
        assert!(
            ScoringConfig::parse(encoded).is_err(),
            "should reject: {low} {high}"
        );
    }
}

#[test]
fn tied_scores_share_a_rank_and_nobody_is_behind_by_zero() {
    let config = one_factor(2, 100);
    let now = vec![
        person("low", &[("value", 1.0)]),
        person("tie_a", &[("value", 5.0)]),
        person("tie_b", &[("value", 5.0)]),
    ];
    let report = score(&config, &now, &[]);
    let of = |id: &str| {
        report
            .people
            .iter()
            .find(|item| item.id == id)
            .unwrap_or_else(|| panic!("{id} is present"))
    };
    assert_eq!(of("tie_a").rank, of("tie_b").rank);
    assert_eq!(of("tie_a").rank, Some(1));
    assert!(of("tie_a").ahead.is_none());
    assert!(of("tie_b").ahead.is_none());
    let Some(behind) = of("low").ahead.as_ref() else {
        panic!("low has someone ahead");
    };
    assert!(behind.gap > 0, "{behind:?}");
}

#[test]
fn the_score_is_one_rounding_of_the_unrounded_pillars() {
    let config = ScoringConfig {
        pillars: (0..4)
            .map(|index| Pillar {
                id: format!("p{index}"),
                label: format!("P{index}"),
                weight: 25,
                factors: vec![Factor {
                    id: format!("f{index}"),
                    label: format!("F{index}"),
                    source: FactorSource::Builtin {
                        metric_key: format!("git.factor_{index}"),
                    },
                    direction: Direction::HigherIsBetter,
                    weight: 100,
                    unit: None,
                }],
            })
            .collect(),
        ..one_factor(2, 100)
    };
    let now = vec![
        person("low", &[("f0", 1.0), ("f1", 1.0), ("f2", 1.0), ("f3", 1.0)]),
        person(
            "high",
            &[("f0", 2.0), ("f1", 2.0), ("f2", 2.0), ("f3", 2.0)],
        ),
    ];
    let report = score(&config, &now, &[]);
    let Some(high) = report.people.iter().find(|item| item.id == "high") else {
        panic!("high is scored");
    };
    let points: i32 = high.pillars.iter().map(|pillar| pillar.points).sum();
    assert_eq!(high.score, Some(75), "{high:?}");
    assert_eq!(points, 75, "{high:?}");
    assert_eq!(high.band_id.as_deref(), Some("strong"));
}

#[test]
fn a_caller_who_cannot_see_everyone_does_not_get_the_org_split() {
    let config = one_factor(2, 100);
    let now = vec![
        person("a", &[("value", 1.0)]),
        person("b", &[("value", 2.0)]),
        person("c", &[("value", 3.0)]),
    ];
    let prior = vec![
        person("a", &[("value", 1.0)]),
        person("b", &[("value", 1.0)]),
        person("c", &[("value", 1.0)]),
    ];
    let report = score(&config, &now, &prior);
    let visible = ["a".to_owned(), "b".to_owned()].into_iter().collect();
    let viewed = view_for(&report, &visible);
    assert_eq!(viewed.scored, 2);
    assert_eq!(viewed.people.len(), 2);
    let Some(bee) = viewed.people.iter().find(|item| item.id == "b") else {
        panic!("b is visible");
    };
    let Some(change) = bee.change.as_ref() else {
        panic!("b has a change");
    };
    assert!(change.from_team.is_none(), "{change:?}");
    assert!(change.from_you.is_none(), "{change:?}");
    assert!(viewed.people.iter().all(|person| {
        person
            .ahead
            .as_ref()
            .is_none_or(|ahead| ahead.person_id != "c")
    }));
}

#[test]
fn an_unscored_hidden_person_does_not_hide_the_change_split() {
    let config = one_factor(2, 100);
    let mut now = Vec::new();
    let mut prior = Vec::new();
    for index in 0..23 {
        let id = format!("s{index:02}");
        now.push(person(&id, &[("value", f64::from(index + 1))]));
        prior.push(person(&id, &[("value", 1.0)]));
    }
    for index in 0..3 {
        let id = format!("u{index}");
        now.push(person(&id, &[]));
        prior.push(person(&id, &[]));
    }
    let report = score(&config, &now, &prior);
    assert_eq!(report.people.len(), 26);
    assert_eq!(report.scored, 23);

    let mut visible: std::collections::HashSet<String> =
        (0..23).map(|index| format!("s{index:02}")).collect();
    visible.insert("u0".to_owned());
    visible.insert("u1".to_owned());
    let viewed = view_for(&report, &visible);
    assert_eq!(viewed.people.len(), 25);
    assert_eq!(viewed.scored, 23);
    let Some(person) = viewed.people.iter().find(|item| item.id == "s01") else {
        panic!("s01 is visible");
    };
    let Some(change) = person.change.as_ref() else {
        panic!("s01 has a change");
    };
    assert!(change.from_you.is_some(), "{change:?}");
    assert!(change.from_team.is_some(), "{change:?}");

    visible.remove("s00");
    let hidden_scored = view_for(&report, &visible);
    let Some(person) = hidden_scored.people.iter().find(|item| item.id == "s01") else {
        panic!("s01 is still visible");
    };
    let Some(change) = person.change.as_ref() else {
        panic!("s01 still has a change");
    };
    assert!(change.from_you.is_none(), "{change:?}");
    assert!(change.from_team.is_none(), "{change:?}");
}

#[test]
fn a_hidden_person_scored_only_in_the_prior_window_hides_the_change_split() {
    let config = one_factor(2, 100);
    let mut now = Vec::new();
    let mut prior = Vec::new();
    for index in 0..23 {
        let id = format!("s{index:02}");
        now.push(person(&id, &[("value", f64::from(index + 1))]));
        prior.push(person(&id, &[("value", 1.0)]));
    }
    now.push(person("gone", &[]));
    prior.push(person("gone", &[("value", 50.0)]));
    let report = score(&config, &now, &prior);
    assert_eq!(report.scored, 23);

    let visible: std::collections::HashSet<String> =
        (0..23).map(|index| format!("s{index:02}")).collect();
    let hidden_scored = view_for(&report, &visible);
    let Some(person) = hidden_scored.people.iter().find(|item| item.id == "s01") else {
        panic!("s01 is still visible");
    };
    let Some(change) = person.change.as_ref() else {
        panic!("s01 still has a change");
    };
    assert!(change.from_you.is_none(), "{change:?}");
    assert!(change.from_team.is_none(), "{change:?}");
}

fn work_and_review() -> ScoringConfig {
    let pillar = |id: &str, factor: &str| Pillar {
        id: id.to_owned(),
        label: id.to_owned(),
        weight: 50,
        factors: vec![Factor {
            id: factor.to_owned(),
            label: factor.to_owned(),
            source: FactorSource::Builtin {
                metric_key: format!("git.{factor}"),
            },
            direction: Direction::HigherIsBetter,
            weight: 100,
            unit: None,
        }],
    };
    ScoringConfig {
        pillars: vec![pillar("work", "merged"), pillar("review", "reviews")],
        ..one_factor(2, 100)
    }
}

#[test]
fn a_person_with_no_value_in_one_pillar_is_scored_on_the_other_pillars() {
    let now = vec![
        person("a", &[("merged", 1.0), ("reviews", 1.0)]),
        person("b", &[("merged", 2.0), ("reviews", 2.0)]),
        person("no-reviews", &[("merged", 3.0)]),
        person("d", &[("merged", 4.0), ("reviews", 4.0)]),
    ];

    let report = score(&work_and_review(), &now, &[]);

    let Some(scored) = report.people.iter().find(|item| item.id == "no-reviews") else {
        panic!("the person is in the report");
    };
    assert!(scored.scored, "{scored:?}");
    let pillars: Vec<&str> = scored
        .pillars
        .iter()
        .map(|pillar| pillar.id.as_str())
        .collect();
    assert_eq!(pillars, ["work"]);
    assert_eq!(scored.pillars[0].weight, 100);
    assert_eq!(Some(scored.pillars[0].points), scored.score);
    assert_eq!(Some(scored.pillars[0].level), scored.score);
}

#[test]
fn a_pillar_without_values_for_anyone_does_not_stop_the_run() {
    let now = vec![
        person("a", &[("merged", 1.0)]),
        person("b", &[("merged", 2.0)]),
        person("c", &[("merged", 3.0)]),
        person("d", &[("merged", 4.0)]),
    ];

    let report = score(&work_and_review(), &now, &[]);

    assert_eq!(report.scored, 4);
}

#[test]
fn a_config_without_a_label_still_reads_1_0() {
    let config = ScoringConfig {
        scoring_version: None,
        ..one_factor(2, 100)
    };

    assert_eq!(config.label(), "1.0");
}
