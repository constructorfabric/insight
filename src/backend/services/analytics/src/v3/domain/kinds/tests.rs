use serde_json::json;

use super::*;

fn datasets() -> crate::v3::store::datasets::memory::MemoryDatasets {
    crate::v3::store::datasets::memory::MemoryDatasets::at(chrono::Utc::now())
}

fn nowhere() -> crate::v3::domain::query::metric_query::QueryScope {
    crate::v3::domain::query::metric_query::QueryScope::test()
}

#[test]
fn a_widget_names_the_metric_it_draws() {
    let body = json!({ "type": "stat", "metric": "commits", "value": "total" });

    assert_eq!(
        refers_to(DefinitionKind::Widget, &body),
        vec![Reference::new(DefinitionKind::Metric, "commits")]
    );
}

#[test]
fn a_dashboard_names_its_widgets_in_either_form() {
    let listed = json!({ "items": [{ "widget": "a" }, { "heading": "b" }] });
    let shorthand = json!({ "widgets": ["a"] });

    let expected = vec![Reference::new(DefinitionKind::Widget, "a")];

    assert_eq!(refers_to(DefinitionKind::Dashboard, &listed), expected);
    assert_eq!(refers_to(DefinitionKind::Dashboard, &shorthand), expected);
}

#[test]
fn a_metric_names_no_definition() {
    let body = json!({ "table": "events", "fields": [] });

    assert!(refers_to(DefinitionKind::Metric, &body).is_empty());
}

#[test]
fn a_composite_names_each_metric_it_combines_once() {
    let body = json!({ "combine": { "a": "incidents", "b": "deploys", "c": "incidents" } });

    assert_eq!(
        refers_to(DefinitionKind::Metric, &body),
        vec![
            Reference::new(DefinitionKind::Metric, "incidents"),
            Reference::new(DefinitionKind::Metric, "deploys"),
        ]
    );
}

#[test]
fn renaming_leaves_a_body_that_never_named_the_old_name_alone() {
    let cases = [
        (
            DefinitionKind::Widget,
            json!({ "type": "stat", "metric": "other", "value": "total" }),
        ),
        (DefinitionKind::Dashboard, json!({ "widgets": ["other"] })),
        (DefinitionKind::Metric, json!({ "table": "old" })),
    ];

    for (kind, body) in cases {
        assert_eq!(
            rename_reference(kind, body.clone(), "old", "new"),
            body,
            "should be untouched: {kind:?}"
        );
    }
}

#[test]
fn renaming_rewrites_every_place_a_kind_may_name_another() {
    let cases = [
        (
            DefinitionKind::Widget,
            json!({ "type": "stat", "metric": "old", "value": "total" }),
            json!({ "type": "stat", "metric": "new", "value": "total" }),
        ),
        (
            DefinitionKind::Dashboard,
            json!({ "items": [{ "widget": "old" }] }),
            json!({ "items": [{ "widget": "new" }] }),
        ),
        (
            DefinitionKind::Dashboard,
            json!({ "widgets": ["old", "kept"] }),
            json!({ "widgets": ["new", "kept"] }),
        ),
        (
            DefinitionKind::Dashboard,
            json!({ "widgets": "old" }),
            json!({ "widgets": "new" }),
        ),
        (
            DefinitionKind::Metric,
            json!({ "combine": { "a": "old", "b": "kept" } }),
            json!({ "combine": { "a": "new", "b": "kept" } }),
        ),
    ];

    for (kind, before, after) in cases {
        assert_eq!(
            rename_reference(kind, before.clone(), "old", "new"),
            after,
            "should be rewritten: {before}"
        );
    }
}

#[test]
fn renaming_several_at_once_renames_each_reference_once() {
    let pairs = [("a", "b"), ("b", "c")];
    let board = json!({ "items": [{ "widget": "a" }, { "widget": "b" }, { "widget": "kept" }] });

    assert_eq!(
        rename_references(DefinitionKind::Dashboard, board, &pairs),
        json!({ "items": [{ "widget": "b" }, { "widget": "c" }, { "widget": "kept" }] })
    );
    assert_eq!(
        rename_references(
            DefinitionKind::Widget,
            json!({ "type": "stat", "metric": "a", "detail": "b" }),
            &pairs
        ),
        json!({ "type": "stat", "metric": "b", "detail": "c" })
    );
}

#[test]
fn only_the_kinds_that_can_name_a_kind_are_worth_reading() {
    assert_eq!(
        referred_to_by(DefinitionKind::Metric),
        &[DefinitionKind::Widget, DefinitionKind::Metric]
    );
    assert_eq!(
        referred_to_by(DefinitionKind::Widget),
        &[DefinitionKind::Dashboard]
    );
    assert!(referred_to_by(DefinitionKind::Dashboard).is_empty());
}

#[test]
fn every_kind_a_body_names_lists_the_naming_kind_among_its_holders() {
    let cases = [
        (
            DefinitionKind::Metric,
            json!({ "table": "events", "fields": [] }),
        ),
        (
            DefinitionKind::Metric,
            json!({ "combine": { "a": "incidents", "b": "deploys" } }),
        ),
        (
            DefinitionKind::Widget,
            json!({ "type": "stat", "metric": "commits", "value": "total" }),
        ),
        (
            DefinitionKind::Dashboard,
            json!({ "items": [{ "widget": "chart" }] }),
        ),
    ];

    for (kind, body) in cases {
        for reference in refers_to(kind, &body) {
            assert!(
                referred_to_by(reference.kind).contains(&kind),
                "{kind:?} names {reference:?}, so it must be among that kind's holders"
            );
        }
    }
}

#[tokio::test]
async fn a_dashboard_is_checked_through_the_kind_it_was_stored_under() {
    let body = json!({ "time_ranges": ["since_the_beginning"] });
    let store = crate::v3::store::definitions::memory::MemoryDefinitions::new();

    let people = nowhere();
    let over = metric::CompileAgainst {
        database: "insight_datasets",
        people: &people,
    };
    let refusal = check(DefinitionKind::Dashboard, &body, &store, &datasets(), over).await;

    assert!(
        matches!(refusal, Err(KindError::Range(_))),
        "got {refusal:?}"
    );
}

#[tokio::test]
async fn a_widget_naming_a_detail_that_is_not_there_is_refused() {
    let store = crate::v3::store::definitions::memory::MemoryDefinitions::new();
    let metric = crate::v3::domain::definition::DefinitionId::parse("lines_per_day")
        .unwrap_or_else(|error| panic!("the name parses: {error}"));
    store
        .seed(
            DefinitionKind::Metric,
            &metric,
            &json!({
                "table": "events",
                "fields": [{ "column": "lines", "type": "int", "agg": "sum", "as_name": "total" }]
            }),
        )
        .await
        .unwrap_or_else(|error| panic!("the store accepts it: {error}"));
    let body = json!({
        "type": "stat", "metric": "lines_per_day", "detail": "nowhere", "value": "total"
    });

    let people = nowhere();
    let over = metric::CompileAgainst {
        database: "insight_datasets",
        people: &people,
    };
    let refusal = check(DefinitionKind::Widget, &body, &store, &datasets(), over).await;

    assert!(
        matches!(refusal, Err(KindError::Widget(widget::WidgetError::NoMetric(ref named))) if named == "nowhere"),
        "got {refusal:?}"
    );
}

async fn seeded(
    metrics: &[(&str, serde_json::Value)],
) -> crate::v3::store::definitions::memory::MemoryDefinitions {
    let store = crate::v3::store::definitions::memory::MemoryDefinitions::new();
    for (id, body) in metrics {
        let id = crate::v3::domain::definition::DefinitionId::parse(id)
            .unwrap_or_else(|error| panic!("the name parses: {error}"));
        store
            .seed(DefinitionKind::Metric, &id, body)
            .await
            .unwrap_or_else(|error| panic!("the store accepts it: {error}"));
    }

    store
}

fn deploys_by_team(table: &str, counted: &str) -> serde_json::Value {
    json!({
        "table": table,
        "fields": [
            { "column": "team", "type": "string", "as_name": "team" },
            { "column": "repo", "type": "string", "agg": "max", "as_name": "last_repo" },
            { "column": "repo", "type": "string", "agg": "count", "as_name": counted }
        ],
        "group_by": ["team"]
    })
}

fn deploys_by_day(table: &str, counted: &str) -> serde_json::Value {
    json!({
        "table": table,
        "time": { "column": "finished_at" },
        "fields": [{ "column": "repo", "type": "string", "agg": "count", "as_name": counted }]
    })
}

async fn checked_widget(
    body: &serde_json::Value,
    store: &crate::v3::store::definitions::memory::MemoryDefinitions,
    datasets: &crate::v3::store::datasets::memory::MemoryDatasets,
) -> Result<(), KindError> {
    let people = nowhere();
    let over = metric::CompileAgainst {
        database: "insight_datasets",
        people: &people,
    };

    check(DefinitionKind::Widget, body, store, datasets, over).await
}

fn assert_stat_judged(
    metric: &str,
    value: &str,
    refused_as: Option<&str>,
    outcome: &Result<(), KindError>,
) {
    match refused_as {
        None => assert!(
            outcome.is_ok(),
            "should save `{value}` of `{metric}`: {outcome:?}"
        ),
        Some(kind) => {
            let said = format!("`{value}` of metric `{metric}` is {kind}");
            assert!(
                matches!(
                    outcome,
                    Err(KindError::Widget(refusal @ widget::WidgetError::StatNotANumber { .. }))
                        if refusal.to_string().contains(&said)
                ),
                "should refuse `{value}` of `{metric}` saying \"{said}\": {outcome:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_stat_is_saved_only_over_a_column_that_is_a_number() {
    let store = seeded(&[
        ("deploys_by_team", deploys_by_team("deploys", "deploys")),
        (
            "incidents_by_team",
            deploys_by_team("incidents", "incidents"),
        ),
        (
            "deploy_mix",
            json!({
                "combine": { "d": "deploys_by_team", "i": "incidents_by_team" },
                "group_by": ["team"],
                "fields": [
                    { "as_name": "last_repo", "field": "d.last_repo" },
                    { "as_name": "deploys", "field": "d.deploys" },
                    { "as_name": "incidents", "field": "i.incidents" },
                    { "as_name": "incidents_per_deploy", "divide": ["incidents", "deploys"] }
                ]
            }),
        ),
        ("deploys_by_day", deploys_by_day("deploys", "deploys")),
        ("incidents_by_day", deploys_by_day("incidents", "incidents")),
        (
            "daily_mix",
            json!({
                "combine": { "d": "deploys_by_day", "i": "incidents_by_day" },
                "fields": [
                    { "as_name": "deploys", "field": "d.deploys" },
                    { "as_name": "incidents", "field": "i.incidents" }
                ]
            }),
        ),
    ])
    .await;
    let cases = [
        ("deploys_by_team", "last_repo", Some("text")),
        ("deploys_by_team", "team", Some("text")),
        ("deploys_by_team", "deploys", None),
        ("deploy_mix", "last_repo", Some("text")),
        ("deploy_mix", "team", Some("text")),
        ("deploy_mix", "deploys", None),
        ("deploy_mix", "incidents_per_deploy", None),
        ("deploys_by_day", "bucket", Some("a date")),
        ("deploys_by_day", "deploys", None),
        ("daily_mix", "bucket", Some("a date")),
        ("daily_mix", "incidents", None),
    ];

    for (metric, value, refused_as) in cases {
        let body = json!({ "type": "stat", "metric": metric, "value": value });
        let outcome = checked_widget(&body, &store, &datasets()).await;

        assert_stat_judged(metric, value, refused_as, &outcome);
    }
}

async fn ready_dataset(
    datasets: &crate::v3::store::datasets::memory::MemoryDatasets,
    named: &str,
    declaration: &serde_json::Value,
) {
    let name = crate::v3::domain::definition::DefinitionId::parse(named)
        .unwrap_or_else(|error| panic!("the name parses: {error}"));
    let attempt = datasets
        .take_create(&name, declaration)
        .await
        .unwrap_or_else(|error| panic!("the dataset is declarable: {error}"))
        .attempt();

    for written in [
        crate::v3::domain::datasets::Finish::Provisioned(format!("ds_{named}_1")),
        crate::v3::domain::datasets::Finish::Ready,
    ] {
        datasets
            .finish(&name, &attempt.token, written)
            .await
            .unwrap_or_else(|error| panic!("the dataset becomes ready: {error}"));
    }
}

#[tokio::test]
async fn a_stat_over_a_ready_dataset_is_judged_by_the_declared_type() {
    let datasets = datasets();
    let declaration = json!({
        "title": "Pull requests",
        "fields": [
            { "name": "author", "path": "author", "type": "string" },
            { "name": "lines", "path": "lines", "type": "int" }
        ]
    });
    ready_dataset(&datasets, "pull_requests", &declaration).await;

    let store = seeded(&[(
        "pull_request_sizes",
        json!({
            "dataset": "pull_requests",
            "fields": [
                { "field": "author", "type": "int", "as_name": "author" },
                { "field": "lines", "type": "string", "as_name": "lines" }
            ]
        }),
    )])
    .await;

    for (value, refused_as) in [("author", Some("text")), ("lines", None)] {
        let body = json!({ "type": "stat", "metric": "pull_request_sizes", "value": value });
        let outcome = checked_widget(&body, &store, &datasets).await;

        assert_stat_judged("pull_request_sizes", value, refused_as, &outcome);
    }
}

#[tokio::test]
async fn a_widget_is_refused_while_its_dataset_cannot_be_read() {
    let datasets = datasets();
    ready_dataset(
        &datasets,
        "pull_requests",
        &json!({ "fields": "not a list" }),
    )
    .await;
    let store = seeded(&[(
        "authors",
        json!({
            "dataset": "pull_requests",
            "fields": [{ "field": "author", "type": "string", "as_name": "author" }]
        }),
    )])
    .await;
    let body = json!({ "type": "stat", "metric": "authors", "value": "author" });

    let outcome = checked_widget(&body, &store, &datasets).await;

    assert!(
        matches!(outcome, Err(KindError::Datasets(_))),
        "got {outcome:?}"
    );
}

#[tokio::test]
async fn a_stat_is_not_judged_by_type_while_its_dataset_is_not_ready() {
    let store = seeded(&[(
        "authors",
        json!({
            "dataset": "pull_requests",
            "fields": [{ "field": "author", "type": "string", "as_name": "author" }]
        }),
    )])
    .await;
    let body = json!({ "type": "stat", "metric": "authors", "value": "author" });

    let outcome = checked_widget(&body, &store, &datasets()).await;

    assert!(outcome.is_ok(), "got {outcome:?}");
}

#[tokio::test]
async fn a_person_on_a_dataset_field_says_that_the_dataset_resolves_its_people() {
    let datasets = datasets();
    let store = seeded(&[]).await;
    let people = nowhere();
    let over = metric::CompileAgainst {
        database: "insight_datasets",
        people: &people,
    };
    let body = json!({
        "dataset": "members",
        "fields": [{ "field": "email", "type": "string", "as_name": "member", "person": "email" }]
    });

    let outcome = check(DefinitionKind::Metric, &body, &store, &datasets, over).await;

    let Err(KindError::Unanswerable(found)) = outcome else {
        panic!("a person read past the declaration is refused: {outcome:?}");
    };
    assert!(
        found
            .iter()
            .any(|violation| violation.field == "fields[0].person"
                && violation.detail.contains("leave out `person`")),
        "{found:?}"
    );
}

#[tokio::test]
async fn an_in_filter_on_a_datetime_or_bool_dataset_field_is_refused_when_saved() {
    let datasets = datasets();
    let declaration = json!({
        "title": "Pull requests",
        "fields": [
            { "name": "author", "path": "author", "type": "string" },
            { "name": "merged", "path": "merged", "type": "bool" },
            { "name": "opened", "path": "opened", "type": "datetime" }
        ]
    });
    ready_dataset(&datasets, "pull_requests", &declaration).await;
    let store = seeded(&[]).await;
    let people = nowhere();

    for (field, r#type, value, refused) in [
        ("author", "string", json!(["ada", "bob"]), false),
        ("merged", "string", json!([true]), true),
        ("opened", "string", json!(["2026-09-01"]), true),
    ] {
        let body = json!({
            "dataset": "pull_requests",
            "fields": [{ "agg": "count", "type": "int", "as_name": "total" }],
            "filters": [{ "field": field, "type": r#type, "op": "in", "value": value }]
        });
        let over = metric::CompileAgainst {
            database: "insight_datasets",
            people: &people,
        };

        let outcome = check(DefinitionKind::Metric, &body, &store, &datasets, over).await;

        let refusal = match &outcome {
            Err(KindError::Unanswerable(found)) => found.iter().any(|violation| {
                violation.field == "filters[0].field" && violation.detail.contains("`in` compares")
            }),
            _ => false,
        };
        assert_eq!(refusal, refused, "`in` on {field}: {outcome:?}");
    }
}
