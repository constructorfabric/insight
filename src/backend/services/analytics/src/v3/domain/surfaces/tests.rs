use std::error::Error;

use serde_json::json;

use super::*;
use crate::v3::domain::query::metric_query::{MetricRunner, People};
use crate::v3::store::definitions::memory::MemoryDefinitions;

mod composite;

type R = Result<(), Box<dyn Error>>;

impl Surfaces<'_> {
    async fn stored_as(
        &self,
        kind: DefinitionKind,
        id: &DefinitionId,
        body: &serde_json::Value,
    ) -> Result<(), CustomError> {
        kinds::check(kind, body, self.definitions, self.datasets, self.over).await?;

        self.definitions
            .create(kind, id, &DefinitionLabel::of_id(id), body)
            .await
            .map_err(CustomError::Store)
    }
}

struct Fixture {
    definitions: MemoryDefinitions,
    datasets: crate::v3::store::datasets::memory::MemoryDatasets,
    metrics: MetricRunner,
}

impl Fixture {
    async fn new() -> Self {
        let client = || {
            insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                "http://clickhouse.invalid",
                "insight",
            ))
        };

        let fixture = Self {
            definitions: MemoryDefinitions::new(),
            metrics: MetricRunner::for_tests(client(), People::new("identity")),
            datasets: crate::v3::store::datasets::memory::MemoryDatasets::at(chrono::Utc::now()),
        };

        for (named, declaration) in [("commits", commits()), ("pull_requests", pull_requests())] {
            fixture
                .a_ready_dataset(named, &declaration)
                .await
                .unwrap_or_else(|error| panic!("`{named}` should be declarable: {error}"));
        }

        fixture
    }

    async fn a_ready_dataset(&self, named: &str, declaration: &serde_json::Value) -> R {
        let name = name(named);
        let attempt = self
            .datasets
            .take_create(&name, declaration)
            .await?
            .attempt();
        for written in [
            crate::v3::domain::datasets::Finish::Provisioned(format!("ds_{named}_1")),
            crate::v3::domain::datasets::Finish::Ready,
        ] {
            self.datasets.finish(&name, &attempt.token, written).await?;
        }

        Ok(())
    }

    fn metric_runs(&self) -> crate::v3::domain::metric_run::MetricRuns<'_> {
        crate::v3::domain::metric_run::MetricRuns::new(
            &self.definitions,
            &self.metrics,
            &self.datasets,
            "insight_datasets",
        )
    }

    fn surfaces(&self) -> Surfaces<'_> {
        self.surfaces_as(me())
    }

    fn surfaces_as(&self, person: PersonId) -> Surfaces<'_> {
        Surfaces::new(
            &self.definitions,
            &self.datasets,
            "insight_datasets",
            self.metrics.scope(),
            Caller::admin(person),
        )
    }
}

fn me() -> PersonId {
    PersonId::new(uuid::Uuid::from_u128(1))
}

fn someone_else() -> PersonId {
    PersonId::new(uuid::Uuid::from_u128(2))
}

fn legacy() -> crate::v3::domain::query::time_window::WindowRequest {
    crate::v3::domain::query::time_window::WindowRequest::parse(None, None)
        .unwrap_or_else(|error| panic!("an empty request parses: {error}"))
}

fn ranged(token: &str) -> crate::v3::domain::query::time_window::WindowRequest {
    crate::v3::domain::query::time_window::WindowRequest::parse(Some(token), None)
        .unwrap_or_else(|error| panic!("`{token}` parses: {error}"))
}

fn name(value: &str) -> DefinitionId {
    let Ok(parsed) = DefinitionId::parse(value) else {
        panic!("should be a valid definition name: {value}");
    };

    parsed
}

fn commits() -> serde_json::Value {
    json!({
        "title": "Commits",
        "fields": [{ "name": "actor", "path": "actor", "type": "string" }]
    })
}

fn pull_requests() -> serde_json::Value {
    json!({
        "title": "Pull requests",
        "fields": [
            { "name": "pull_request", "path": "pull_request", "type": "int" },
            { "name": "opened_at", "path": "opened_at", "type": "datetime" },
            { "name": "merged_at", "path": "merged_at", "type": "datetime" }
        ]
    })
}

fn metric_body() -> serde_json::Value {
    json!({
        "dataset": "commits",
        "fields": [
            {"field": "actor", "type": "string", "as_name": "actor"},
            {"field": "actor", "type": "string", "agg": "count", "as_name": "total"}
        ],
        "group_by": ["actor"]
    })
}

mod what_the_dataset_answers {
    use super::*;

    fn refused(error: &CustomError) -> Vec<(String, String)> {
        let CustomError::Unanswerable(violations) = error else {
            panic!("should be refused as unanswerable: {error:?}");
        };

        violations
            .iter()
            .map(|violation| (violation.field.clone(), violation.detail.clone()))
            .collect()
    }

    async fn refusal_of(body: &serde_json::Value) -> CustomError {
        let fixture = Fixture::new().await;
        let Err(error) = fixture
            .surfaces()
            .stored_as(DefinitionKind::Metric, &name("asked"), body)
            .await
        else {
            panic!("the dataset cannot answer this: {body}");
        };

        error
    }

    #[tokio::test]
    async fn a_metric_naming_a_field_the_dataset_never_declared_is_refused_on_write() {
        let error = refusal_of(&json!({
            "dataset": "commits",
            "fields": [{"field": "lines", "type": "int", "agg": "sum", "as_name": "total"}]
        }))
        .await;

        let violations = refused(&error);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].0, "fields[0].field");
        assert!(violations[0].1.contains("`lines`"), "{violations:?}");
    }

    #[tokio::test]
    async fn a_metric_summing_a_field_no_number_lives_in_is_refused_on_write() {
        let error = refusal_of(&json!({
            "dataset": "commits",
            "fields": [{"field": "actor", "type": "string", "agg": "sum", "as_name": "total"}]
        }))
        .await;

        let violations = refused(&error);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].0, "fields[0].field");
    }

    #[tokio::test]
    async fn a_metric_comparing_a_field_against_another_type_is_refused_on_write() {
        let error = refusal_of(&json!({
            "dataset": "commits",
            "fields": [{"field": "actor", "type": "string", "as_name": "actor"}],
            "filters": [{"field": "actor", "type": "string", "op": "eq", "value": 7}]
        }))
        .await;

        assert_eq!(refused(&error)[0].0, "filters[0].field");
    }

    #[tokio::test]
    async fn a_metric_windowing_by_a_field_holding_no_date_is_refused_on_write() {
        let error = refusal_of(&json!({
            "dataset": "commits",
            "time": {"field": "actor", "type": "datetime"},
            "fields": [{"field": "actor", "type": "string", "agg": "count", "as_name": "total"}]
        }))
        .await;

        assert_eq!(refused(&error)[0].0, "time.field");
    }

    #[tokio::test]
    async fn a_metric_wrong_in_several_places_is_refused_once_with_all_of_them() {
        let error = refusal_of(&json!({
            "dataset": "commits",
            "fields": [
                {"field": "lines", "type": "int", "agg": "sum", "as_name": "total"},
                {"field": "repository", "type": "string", "as_name": "repository"}
            ]
        }))
        .await;

        let violations = refused(&error);
        assert_eq!(
            violations
                .iter()
                .map(|(at, _)| at.clone())
                .collect::<Vec<_>>(),
            vec!["fields[0].field", "fields[1].field"]
        );
    }

    #[tokio::test]
    async fn a_metric_reaching_into_the_record_itself_is_refused_on_write() {
        let cases = [
            (
                json!({
                    "dataset": "commits",
                    "fields": [{"json": "actor", "type": "string", "as_name": "actor"}]
                }),
                "fields[0].json",
            ),
            (
                json!({
                    "dataset": "commits",
                    "fields": [{"column": "actor", "type": "string", "as_name": "actor"}]
                }),
                "fields[0].column",
            ),
            (
                json!({
                    "dataset": "commits",
                    "fields": [{
                        "field": "actor", "type": "string", "as_name": "actor",
                        "person": "email"
                    }]
                }),
                "fields[0].person",
            ),
            (
                json!({
                    "dataset": "commits",
                    "fields": [{"field": "actor", "type": "string", "as_name": "actor"}],
                    "filters": [{"json": "actor", "type": "string", "op": "eq", "value": "a"}]
                }),
                "filters[0].json",
            ),
            (
                json!({
                    "dataset": "commits",
                    "time": {"column": "committed_at"},
                    "fields": [{"field": "actor", "type": "string", "as_name": "actor"}]
                }),
                "time.column",
            ),
            (
                json!({
                    "dataset": "commits",
                    "fields": [{
                        "field": "actor", "type": "string", "as_name": "actor",
                        "where": {"field": "actor", "type": "string", "op": "eq", "value": "a"}
                    }]
                }),
                "fields[0].where",
            ),
        ];

        for (body, at) in cases {
            let error = refusal_of(&body).await;

            assert_eq!(
                refused(&error).first().map(|(field, _)| field.clone()),
                Some(at.to_owned()),
                "should be refused at {at}: {body}"
            );
        }
    }

    #[tokio::test]
    async fn a_metric_the_compiler_would_refuse_is_refused_on_write() {
        let cases = [
            (
                json!({ "dataset": "commits", "fields": [] }),
                "a metric must select at least one field",
            ),
            (
                json!({
                    "dataset": "commits",
                    "fields": [{"type": "int", "as_name": "x"}]
                }),
                "must name",
            ),
            (
                json!({
                    "dataset": "commits",
                    "fields": [
                        {"field": "actor", "type": "string", "as_name": "actor"},
                        {"field": "actor", "type": "string", "agg": "count", "as_name": "n"}
                    ]
                }),
                "`actor` is selected beside an aggregate",
            ),
            (
                json!({
                    "dataset": "commits",
                    "fields": [{"field": "actor", "type": "string", "as_name": "an actor"}]
                }),
                "1-128 characters",
            ),
        ];

        for (body, said) in cases {
            let fixture = Fixture::new().await;
            let Err(error) = fixture
                .surfaces()
                .stored_as(DefinitionKind::Metric, &name("asked"), &body)
                .await
            else {
                panic!("the compiler would refuse this: {body}");
            };

            assert!(
                error.to_string().contains(said),
                "should mention {said:?}: {error}"
            );
        }
    }

    #[tokio::test]
    async fn a_metric_may_group_by_the_bucket_a_window_injects() -> R {
        let fixture = Fixture::new().await;
        fixture
            .surfaces()
            .stored_as(
                DefinitionKind::Metric,
                &name("per_day"),
                &json!({
                    "dataset": "pull_requests",
                    "time": {"field": "opened_at"},
                    "group_by": ["bucket"],
                    "fields": [{"agg": "count", "type": "int", "as_name": "total"}]
                }),
            )
            .await?;

        Ok(())
    }

    #[tokio::test]
    async fn a_metric_over_a_dataset_nobody_declared_is_refused_on_write() {
        let error = refusal_of(&json!({
            "dataset": "deploys",
            "fields": [{"field": "actor", "type": "string", "as_name": "actor"}]
        }))
        .await;

        assert!(
            matches!(&error, CustomError::DatasetNotReady(named) if named == "deploys"),
            "{error:?}"
        );
    }
}

fn line_widget(metric: &str, y: &str) -> serde_json::Value {
    json!({"type": "line", "metric": metric, "x": "actor", "y": y})
}

#[tokio::test]
async fn reading_a_definition_that_was_never_stored_reports_it_missing() {
    let fixture = Fixture::new().await;

    let Err(error) = fixture
        .surfaces()
        .get(DefinitionKind::Metric, &name("absent"))
        .await
    else {
        panic!("an unstored metric has no body to read");
    };

    assert!(matches!(error, CustomError::NotFound { .. }), "{error:?}");
    assert!(error.to_string().contains("metric `absent`"), "{error}");
}

#[tokio::test]
async fn a_widget_naming_a_column_its_metric_does_not_produce_is_refused() -> R {
    let fixture = Fixture::new().await;
    let surfaces = fixture.surfaces();
    surfaces
        .stored_as(DefinitionKind::Metric, &name("per-actor"), &metric_body())
        .await?;

    let Err(error) = surfaces
        .stored_as(
            DefinitionKind::Widget,
            &name("chart"),
            &line_widget("per-actor", "lines"),
        )
        .await
    else {
        panic!("the metric produces `total`, not `lines`");
    };

    assert!(matches!(error, CustomError::Widget(_)), "{error:?}");
    assert!(error.to_string().contains("lines"), "{error}");

    Ok(())
}

#[tokio::test]
async fn a_widget_naming_a_metric_that_is_not_stored_is_refused() {
    let fixture = Fixture::new().await;

    let Err(error) = fixture
        .surfaces()
        .stored_as(
            DefinitionKind::Widget,
            &name("chart"),
            &json!({"type": "table", "metric": "absent", "columns": []}),
        )
        .await
    else {
        panic!("a widget cannot draw a metric that is not there");
    };

    assert!(matches!(error, CustomError::Widget(_)), "{error:?}");
}

#[tokio::test]
async fn a_metric_a_widget_still_draws_is_kept_and_its_dependents_named() -> R {
    let fixture = Fixture::new().await;
    let surfaces = fixture.surfaces();
    surfaces
        .stored_as(DefinitionKind::Metric, &name("per-actor"), &metric_body())
        .await?;
    surfaces
        .stored_as(
            DefinitionKind::Widget,
            &name("chart"),
            &line_widget("per-actor", "total"),
        )
        .await?;

    let Err(error) = surfaces
        .delete(DefinitionKind::Metric, &name("per-actor"))
        .await
    else {
        panic!("a metric a widget draws is kept");
    };

    match error {
        CustomError::InUse { used_by, hidden } => {
            assert_eq!(used_by, vec!["chart".to_owned()]);
            assert_eq!(hidden, 0);
        }
        other => panic!("should refuse as in use: {other:?}"),
    }

    Ok(())
}

#[tokio::test]
async fn a_widget_a_dashboard_still_holds_is_kept_and_its_dependents_named() -> R {
    let fixture = Fixture::new().await;
    let surfaces = fixture.surfaces();
    surfaces
        .stored_as(DefinitionKind::Metric, &name("per-actor"), &metric_body())
        .await?;
    surfaces
        .stored_as(
            DefinitionKind::Widget,
            &name("chart"),
            &line_widget("per-actor", "total"),
        )
        .await?;
    surfaces
        .stored_as(
            DefinitionKind::Dashboard,
            &name("board"),
            &json!({"title": "Example board", "widgets": ["chart"]}),
        )
        .await?;

    let Err(error) = surfaces
        .delete(DefinitionKind::Widget, &name("chart"))
        .await
    else {
        panic!("a widget a dashboard holds is kept");
    };

    match error {
        CustomError::InUse { used_by, hidden } => {
            assert_eq!(used_by, vec!["board".to_owned()]);
            assert_eq!(hidden, 0);
        }
        other => panic!("should refuse as in use: {other:?}"),
    }

    Ok(())
}

#[tokio::test]
async fn a_dashboard_holds_widgets_so_nothing_reports_it_as_a_dependent() -> R {
    let fixture = Fixture::new().await;
    let surfaces = fixture.surfaces();
    surfaces
        .stored_as(
            DefinitionKind::Dashboard,
            &name("board"),
            &json!({"title": "Example board", "widgets": []}),
        )
        .await?;

    surfaces
        .delete(DefinitionKind::Dashboard, &name("board"))
        .await?;

    assert!(surfaces.list(DefinitionKind::Dashboard).await?.is_empty());

    Ok(())
}

#[tokio::test]
async fn deleting_a_definition_that_was_never_stored_reports_it_missing() {
    let fixture = Fixture::new().await;

    let Err(error) = fixture
        .surfaces()
        .delete(DefinitionKind::Metric, &name("absent"))
        .await
    else {
        panic!("there is nothing to remove");
    };

    assert!(matches!(error, CustomError::NotFound { .. }), "{error:?}");
}

#[tokio::test]
async fn a_body_that_cannot_be_read_as_a_metric_is_refused_before_it_is_stored() -> R {
    let fixture = Fixture::new().await;

    let refusal = fixture
        .surfaces()
        .stored_as(
            DefinitionKind::Metric,
            &name("broken"),
            &json!({"dataset": "commits"}),
        )
        .await;

    assert!(matches!(refusal, Err(CustomError::Body(_))), "{refusal:?}");

    Ok(())
}

#[tokio::test]
async fn running_a_metric_whose_stored_body_is_not_a_query_reports_the_body() -> R {
    let fixture = Fixture::new().await;
    fixture
        .definitions
        .seed(
            DefinitionKind::Metric,
            &name("broken"),
            &json!({"dataset": "commits"}),
        )
        .await?;

    let Err(error) = fixture.metric_runs().run(&name("broken"), &legacy()).await else {
        panic!("a query with no fields does not deserialize");
    };

    assert!(matches!(error, CustomError::Body(_)), "{error:?}");

    Ok(())
}

#[tokio::test]
async fn running_a_metric_that_was_never_stored_reports_it_missing() {
    let fixture = Fixture::new().await;

    let Err(error) = fixture.metric_runs().run(&name("absent"), &legacy()).await else {
        panic!("there is no such metric to run");
    };

    assert!(matches!(error, CustomError::NotFound { .. }), "{error:?}");
}

#[tokio::test]
async fn listing_names_them_in_the_order_the_store_gives() -> R {
    let fixture = Fixture::new().await;
    let surfaces = fixture.surfaces();
    surfaces
        .stored_as(DefinitionKind::Metric, &name("alpha"), &metric_body())
        .await?;
    surfaces
        .stored_as(DefinitionKind::Metric, &name("beta"), &metric_body())
        .await?;

    assert_eq!(
        surfaces.list(DefinitionKind::Metric).await?,
        vec!["alpha".to_owned(), "beta".to_owned()]
    );

    Ok(())
}

#[tokio::test]
async fn a_stored_metric_reads_back_as_it_was_written() -> R {
    let fixture = Fixture::new().await;
    let surfaces = fixture.surfaces();
    surfaces
        .stored_as(DefinitionKind::Metric, &name("per-actor"), &metric_body())
        .await?;

    assert_eq!(
        surfaces
            .get(DefinitionKind::Metric, &name("per-actor"))
            .await?,
        metric_body()
    );

    Ok(())
}

#[tokio::test]
async fn a_range_asked_of_a_metric_with_no_clock_is_refused_before_any_read() -> R {
    let fixture = Fixture::new().await;
    let surfaces = fixture.surfaces();
    surfaces
        .stored_as(DefinitionKind::Metric, &name("clockless"), &metric_body())
        .await?;
    let Err(error) = fixture
        .metric_runs()
        .run(&name("clockless"), &ranged("P7D"))
        .await
    else {
        panic!("a clockless metric cannot answer a range");
    };

    assert!(
        matches!(
            error,
            CustomError::Compile(
                crate::v3::domain::query::metric_query::MetricQueryError::ClocklessWindow
            )
        ),
        "{error:?}"
    );

    Ok(())
}

mod the_demo_definitions {
    use super::*;

    fn opened() -> serde_json::Value {
        json!({
            "dataset": "pull_requests",
            "time": {"field": "opened_at"},
            "fields": [{"field": "pull_request", "type": "int", "agg": "count", "as_name": "opened"}]
        })
    }

    fn merged() -> serde_json::Value {
        json!({
            "dataset": "pull_requests",
            "time": {"field": "merged_at"},
            "fields": [{"field": "pull_request", "type": "int", "agg": "count", "as_name": "merged"}]
        })
    }

    fn all_time() -> serde_json::Value {
        json!({
            "dataset": "pull_requests",
            "fields": [{"field": "pull_request", "type": "int", "agg": "count", "as_name": "total"}]
        })
    }

    #[tokio::test]
    async fn two_clocks_over_one_table_are_two_storable_metrics() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();

        surfaces
            .stored_as(DefinitionKind::Metric, &name("prs_opened"), &opened())
            .await?;
        surfaces
            .stored_as(DefinitionKind::Metric, &name("prs_merged"), &merged())
            .await?;

        Ok(())
    }

    #[tokio::test]
    async fn a_clocked_line_draws_the_bucket_its_metric_injects() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();
        surfaces
            .stored_as(DefinitionKind::Metric, &name("prs_opened"), &opened())
            .await?;

        surfaces
            .stored_as(
                DefinitionKind::Widget,
                &name("prs_opened_line"),
                &json!({
                    "type": "line",
                    "metric": "prs_opened",
                    "x": "bucket",
                    "y": "opened",
                }),
            )
            .await?;

        Ok(())
    }

    #[tokio::test]
    async fn a_board_offering_all_time_is_stored_with_the_windows_it_offers() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();
        surfaces
            .stored_as(DefinitionKind::Metric, &name("prs_all"), &all_time())
            .await?;
        surfaces
            .stored_as(
                DefinitionKind::Widget,
                &name("prs_all_stat"),
                &json!({"type": "stat", "metric": "prs_all", "value": "total", "label": "Total"}),
            )
            .await?;

        let board = json!({
            "title": "Pull requests",
            "time_ranges": ["PDC", "P7D", "P30D", "PMC", "PQC", "P1Y", "inf"],
            "default_range": "P30D",
            "items": [{"widget": "prs_all_stat"}]
        });
        surfaces
            .stored_as(DefinitionKind::Dashboard, &name("pull_requests"), &board)
            .await?;

        let stored = surfaces
            .get(DefinitionKind::Dashboard, &name("pull_requests"))
            .await?;

        assert_eq!(stored["default_range"], "P30D");
        assert_eq!(stored["time_ranges"][6], "inf");

        Ok(())
    }
}

#[tokio::test]
async fn a_board_offering_a_window_the_server_cannot_resolve_is_not_stored() -> R {
    let fixture = Fixture::new().await;
    let surfaces = fixture.surfaces();

    for board in [
        json!({"title": "Board", "time_ranges": ["P14D"], "items": []}),
        json!({"title": "Board", "time_ranges": ["P30D"], "default_range": "nope", "items": []}),
        json!({"title": "Board", "time_ranges": [30], "items": []}),
    ] {
        let refused = surfaces
            .stored_as(DefinitionKind::Dashboard, &name("board"), &board)
            .await;

        assert!(matches!(refused, Err(CustomError::Range(_))), "{board}");
    }

    Ok(())
}

#[tokio::test]
async fn a_board_that_offers_no_windows_is_stored_as_it_always_was() -> R {
    let fixture = Fixture::new().await;

    fixture
        .surfaces()
        .stored_as(
            DefinitionKind::Dashboard,
            &name("board"),
            &json!({"title": "Board", "items": []}),
        )
        .await?;

    Ok(())
}

#[tokio::test]
async fn a_widget_may_draw_a_metric_arriving_in_the_same_batch() -> R {
    let fixture = Fixture::new().await;

    let batch = vec![
        Definition::new(DefinitionKind::Metric, name("per_actor"), metric_body()),
        Definition::new(
            DefinitionKind::Widget,
            name("chart"),
            line_widget("per_actor", "total"),
        ),
    ];

    fixture.surfaces().check_batch(&batch).await?;

    Ok(())
}

#[tokio::test]
async fn one_refused_body_refuses_the_whole_batch() -> R {
    let fixture = Fixture::new().await;

    let batch = vec![
        Definition::new(DefinitionKind::Metric, name("per_actor"), metric_body()),
        Definition::new(
            DefinitionKind::Widget,
            name("chart"),
            line_widget("per_actor", "no_such_column"),
        ),
    ];

    let refusal = fixture.surfaces().check_batch(&batch).await;

    assert!(
        matches!(refusal, Err(CustomError::Widget(_))),
        "{refusal:?}"
    );

    Ok(())
}

mod creating_and_replacing {
    use super::*;

    fn label(value: &str) -> DefinitionLabel {
        DefinitionLabel::parse(value).unwrap_or_else(|error| panic!("{value}: {error}"))
    }

    #[tokio::test]
    async fn a_create_answers_a_fresh_id_and_two_of_one_name_stand_side_by_side() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();

        let first = surfaces
            .create(DefinitionKind::Metric, &label("Per actor"), &metric_body())
            .await?;
        let second = surfaces
            .create(DefinitionKind::Metric, &label("Per actor"), &metric_body())
            .await?;

        assert_ne!(first, second);
        for id in [&first, &second] {
            let stored = surfaces.read(DefinitionKind::Metric, id).await?;
            assert_eq!(stored.name, "Per actor", "{id:?}");
            assert_eq!(stored.body, metric_body(), "{id:?}");
        }
        assert_eq!(surfaces.list(DefinitionKind::Metric).await?.len(), 2);

        Ok(())
    }

    #[tokio::test]
    async fn a_create_whose_body_is_refused_stores_nothing() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();

        let refused = surfaces
            .create(
                DefinitionKind::Widget,
                &label("Chart"),
                &json!({"type": "table", "metric": "absent", "columns": []}),
            )
            .await;

        assert!(
            matches!(refused, Err(CustomError::Widget(_))),
            "{refused:?}"
        );
        assert!(surfaces.list(DefinitionKind::Widget).await?.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn a_replace_changes_the_name_and_the_body_under_the_same_id() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();
        let id = surfaces
            .create(DefinitionKind::Metric, &label("Before"), &metric_body())
            .await?;
        let narrower = json!({
            "dataset": "commits",
            "fields": [{"field": "actor", "type": "string", "as_name": "actor"}]
        });

        surfaces
            .replace(DefinitionKind::Metric, &id, &label("After"), &narrower)
            .await?;

        let stored = surfaces.read(DefinitionKind::Metric, &id).await?;
        assert_eq!((stored.name.as_str(), stored.body), ("After", narrower));

        Ok(())
    }

    #[tokio::test]
    async fn a_replace_of_an_id_nobody_holds_is_not_found_and_stores_nothing() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();

        let refused = surfaces
            .replace(
                DefinitionKind::Metric,
                &name("nowhere"),
                &label("Nowhere"),
                &metric_body(),
            )
            .await;

        assert!(
            matches!(
                &refused,
                Err(CustomError::NotFound { kind: DefinitionKind::Metric, id }) if id == "nowhere"
            ),
            "{refused:?}"
        );
        assert!(surfaces.list(DefinitionKind::Metric).await?.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn a_dependent_is_reported_by_kind_id_and_name() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();
        let metric = surfaces
            .create(DefinitionKind::Metric, &label("Per actor"), &metric_body())
            .await?;
        let widget = surfaces
            .create(
                DefinitionKind::Widget,
                &label("Actor chart"),
                &line_widget(metric.as_str(), "total"),
            )
            .await?;

        let holders = surfaces
            .dependents_of(DefinitionKind::Metric, &metric)
            .await?;

        assert_eq!(
            holders.holders,
            [Holder {
                kind: DefinitionKind::Widget,
                id: widget.into_string(),
                name: "Actor chart".to_owned(),
            }]
        );
        assert_eq!(holders.hidden, 0);

        Ok(())
    }

    #[tokio::test]
    async fn laying_a_board_out_keeps_its_name() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();
        let board = surfaces
            .create(
                DefinitionKind::Dashboard,
                &label("Team board"),
                &json!({"title": "Team", "widgets": []}),
            )
            .await?;
        let items: Vec<Item> = serde_json::from_value(json!([{ "heading": "Top" }]))?;

        surfaces.arrange(&board, &items).await?;

        let stored = surfaces.read(DefinitionKind::Dashboard, &board).await?;
        assert_eq!(stored.name, "Team board");
        assert_eq!(stored.body["items"], json!([{ "heading": "Top" }]));

        Ok(())
    }
}

mod duplicating_a_dashboard {
    use super::*;
    use crate::v3::domain::access::{Grantee, Level, Owner};
    use crate::v3::domain::dashboards::DashboardCatalogue as _;
    use crate::v3::domain::folders::{self, FolderName, Folders};
    use crate::v3::domain::pins::{self, Pins};
    use crate::v3::domain::sharing::{Grants as _, Shared};
    use crate::v3::domain::tags::{self, TagSet, Tags};

    fn board_body() -> serde_json::Value {
        json!({"title": "Example board", "widgets": []})
    }

    fn admin(person: PersonId) -> Caller {
        Caller::admin(person)
    }

    async fn filed_tagged_and_pinned(
        fixture: &Fixture,
    ) -> Result<(DefinitionId, FolderName), Box<dyn Error>> {
        let board = fixture
            .surfaces()
            .create(DefinitionKind::Dashboard, &copy_name(), &board_body())
            .await?;
        let platform = fixture
            .definitions
            .create_folder(me(), FolderName::parse("Platform")?)
            .await?;
        folders::add(&fixture.definitions, admin(me()), platform.id, &board).await?;
        tags::retag(
            &fixture.definitions,
            admin(me()),
            &board,
            &TagSet::parse(&["Delivery".to_owned(), "Platform".to_owned()])?,
        )
        .await?;
        pins::pin(&fixture.definitions, admin(me()), &board).await?;

        Ok((board, platform.name))
    }

    async fn placed(
        fixture: &Fixture,
        board: &DefinitionId,
        person: PersonId,
    ) -> Result<Vec<String>, Box<dyn Error>> {
        Ok(fixture
            .definitions
            .folders_holding(board, admin(person))
            .await?
            .into_iter()
            .map(|folder| folder.name.as_str().to_owned())
            .collect())
    }

    async fn carried(
        fixture: &Fixture,
        board: &DefinitionId,
    ) -> Result<Vec<String>, Box<dyn Error>> {
        Ok(fixture
            .definitions
            .tags_of(board)
            .await?
            .into_iter()
            .map(|tag| tag.as_str().to_owned())
            .collect())
    }

    fn copy_name() -> DefinitionLabel {
        DefinitionLabel::parse("Board copy").unwrap_or_else(|error| panic!("{error}"))
    }

    #[tokio::test]
    async fn the_copy_is_mine_with_the_body_my_folder_and_the_tags_and_the_source_keeps_them() -> R
    {
        let fixture = Fixture::new().await;
        let (board, folder) = filed_tagged_and_pinned(&fixture).await?;

        let copy = fixture.surfaces().duplicate(&board, &copy_name()).await?;

        assert_ne!(copy, board, "the copy is given an id of its own");
        for held in [&board, &copy] {
            let body = fixture
                .surfaces()
                .get(DefinitionKind::Dashboard, held)
                .await?;
            assert_eq!(body, board_body(), "{held:?}");
            assert_eq!(placed(&fixture, held, me()).await?, [folder.as_str()]);
            assert_eq!(carried(&fixture, held).await?, ["Delivery", "Platform"]);
        }
        let standing = fixture.definitions.standing(&copy, admin(me())).await?;
        assert_eq!(standing.map(|held| held.owner), Some(Owner::Person(me())));
        Ok(())
    }

    #[tokio::test]
    async fn an_editor_s_copy_is_theirs_in_the_folders_they_may_arrange_only() -> R {
        let fixture = Fixture::new().await;
        let (board, _) = filed_tagged_and_pinned(&fixture).await?;
        let editor = someone_else();
        fixture
            .definitions
            .grant(
                Shared::Dashboard(&board),
                Grantee::Person(editor),
                Level::Editor,
                me(),
            )
            .await?;
        let theirs = fixture
            .definitions
            .create_folder(editor, FolderName::parse("Theirs")?)
            .await?;
        folders::add(&fixture.definitions, admin(editor), theirs.id, &board).await?;

        let copy = fixture
            .surfaces_as(editor)
            .duplicate(&board, &copy_name())
            .await?;

        assert_eq!(placed(&fixture, &copy, editor).await?, ["Theirs"]);
        assert_eq!(carried(&fixture, &copy).await?, ["Delivery", "Platform"]);
        let standing = fixture.definitions.standing(&copy, admin(editor)).await?;
        assert_eq!(standing.map(|held| held.owner), Some(Owner::Person(editor)));
        Ok(())
    }

    #[tokio::test]
    async fn the_copy_is_not_pinned_and_the_source_stays_pinned() -> R {
        let fixture = Fixture::new().await;
        let (board, _) = filed_tagged_and_pinned(&fixture).await?;

        let copy = fixture.surfaces().duplicate(&board, &copy_name()).await?;

        fixture
            .surfaces()
            .get(DefinitionKind::Dashboard, &copy)
            .await?;
        let pinned: Vec<String> = fixture
            .definitions
            .pins_of(admin(me()))
            .await?
            .into_iter()
            .map(|listed| listed.id)
            .collect();
        assert_eq!(pinned, [board.as_str()]);
        Ok(())
    }

    #[tokio::test]
    async fn a_copy_of_an_ownerless_dashboard_is_mine_in_no_folder_with_my_own_tags() -> R {
        let fixture = Fixture::new().await;
        fixture
            .surfaces()
            .stored_as(DefinitionKind::Dashboard, &name("board"), &board_body())
            .await?;
        let legacy = fixture.definitions.seed_ownerless_folder("Legacy");
        folders::add(&fixture.definitions, admin(me()), legacy, &name("board")).await?;
        let mine = fixture
            .definitions
            .create_folder(me(), FolderName::parse("Mine")?)
            .await?;
        assert!(
            folders::add(&fixture.definitions, admin(me()), mine.id, &name("board"))
                .await
                .is_err(),
            "an ownerless dashboard does not go in a folder of mine"
        );
        tags::retag(
            &fixture.definitions,
            admin(me()),
            &name("board"),
            &TagSet::parse(&["Delivery".to_owned()])?,
        )
        .await?;

        let copy = fixture
            .surfaces()
            .duplicate(&name("board"), &copy_name())
            .await?;

        assert!(placed(&fixture, &copy, me()).await?.is_empty());
        assert_eq!(carried(&fixture, &copy).await?, ["Delivery"]);
        let standing = fixture.definitions.standing(&copy, admin(me())).await?;
        assert_eq!(standing.map(|held| held.owner), Some(Owner::Person(me())));
        Ok(())
    }

    #[tokio::test]
    async fn a_viewer_may_not_copy_and_someone_who_cannot_see_it_finds_nothing() -> R {
        let fixture = Fixture::new().await;
        let (board, _) = filed_tagged_and_pinned(&fixture).await?;
        let viewer = PersonId::new(uuid::Uuid::from_u128(3));
        fixture
            .definitions
            .grant(
                Shared::Dashboard(&board),
                Grantee::Person(viewer),
                Level::Viewer,
                me(),
            )
            .await?;

        let by_viewer = fixture
            .surfaces_as(viewer)
            .duplicate(&board, &copy_name())
            .await;
        let by_stranger = fixture
            .surfaces_as(someone_else())
            .duplicate(&board, &copy_name())
            .await;

        assert!(
            matches!(by_viewer, Err(CustomError::NotEditor)),
            "{by_viewer:?}"
        );
        assert!(
            matches!(&by_stranger, Err(CustomError::NotFound { id, .. }) if id == board.as_str()),
            "{by_stranger:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_source_that_is_not_there_is_reported_missing_and_nothing_is_written() -> R {
        let fixture = Fixture::new().await;

        let refused = fixture
            .surfaces()
            .duplicate(&name("nowhere"), &copy_name())
            .await;

        assert!(
            matches!(
                &refused,
                Err(CustomError::NotFound { kind: DefinitionKind::Dashboard, id }) if id == "nowhere"
            ),
            "{refused:?}"
        );
        assert!(
            fixture
                .surfaces()
                .list(DefinitionKind::Dashboard)
                .await?
                .is_empty()
        );
        Ok(())
    }
}

fn over_a_dataset() -> serde_json::Value {
    json!({
        "dataset": "deploys",
        "fields": [{ "field": "lines", "type": "int", "agg": "sum", "as_name": "total" }],
        "group_by": [],
        "filters": []
    })
}

fn a_declaration() -> serde_json::Value {
    json!({
        "title": "Deploys",
        "fields": [{ "name": "lines", "path": "lines", "type": "int" }]
    })
}

#[tokio::test]
async fn running_a_metric_over_a_dataset_nobody_declared_says_so() -> R {
    let fixture = Fixture::new().await;
    fixture
        .definitions
        .seed(DefinitionKind::Metric, &name("lines"), &over_a_dataset())
        .await?;

    let Err(error) = fixture.metric_runs().run(&name("lines"), &legacy()).await else {
        panic!("there is no such dataset to read");
    };

    assert!(
        matches!(&error, CustomError::DatasetNotReady(named) if named == "deploys"),
        "{error:?}"
    );

    Ok(())
}

#[tokio::test]
async fn running_a_metric_over_a_dataset_still_being_made_says_so() -> R {
    let fixture = Fixture::new().await;
    fixture
        .definitions
        .seed(DefinitionKind::Metric, &name("lines"), &over_a_dataset())
        .await?;
    fixture
        .datasets
        .take_create(&name("deploys"), &a_declaration())
        .await?;

    let Err(error) = fixture.metric_runs().run(&name("lines"), &legacy()).await else {
        panic!("a dataset still being made has no table to read");
    };

    assert!(
        matches!(error, CustomError::DatasetNotReady(_)),
        "{error:?}"
    );

    Ok(())
}

mod personal_settings {
    use super::*;
    use crate::v3::chat::Proposed;
    use crate::v3::domain::personal::{
        Direction, MetricFormat, PersonalSettings, PersonalSettingsStore as _, SettingsError,
    };

    fn label() -> DefinitionLabel {
        DefinitionLabel::parse("Comments").unwrap_or_else(|error| panic!("{error}"))
    }

    fn reviews() -> serde_json::Value {
        json!({
            "title": "Reviews",
            "fields": [
                { "name": "reviewer", "path": "reviewer", "type": "string", "person": "email" },
                { "name": "repository", "path": "repository", "type": "string" },
                { "name": "comments", "path": "comments", "type": "int" },
                { "name": "reviewed_at", "path": "reviewed_at", "type": "datetime" }
            ]
        })
    }

    fn per_reviewer() -> serde_json::Value {
        json!({
            "dataset": "reviews",
            "time": { "field": "reviewed_at" },
            "fields": [
                { "field": "reviewer", "type": "string", "as_name": "reviewer" },
                { "field": "comments", "type": "int", "agg": "sum", "as_name": "comments" }
            ],
            "group_by": ["reviewer"]
        })
    }

    fn per_repository() -> serde_json::Value {
        json!({
            "dataset": "reviews",
            "fields": [
                { "field": "repository", "type": "string", "as_name": "repository" },
                { "field": "comments", "type": "int", "agg": "sum", "as_name": "comments" }
            ],
            "group_by": ["repository"]
        })
    }

    fn the_settings() -> PersonalSettings {
        PersonalSettings {
            person_field: "reviewer".to_owned(),
            value_field: "comments".to_owned(),
            unit: None,
            format: MetricFormat::Number,
            direction: Direction::HigherIsBetter,
            description: "Review comments left in the period".to_owned(),
            record_columns: None,
        }
    }

    async fn personal_metric(fixture: &Fixture) -> Result<DefinitionId, Box<dyn Error>> {
        fixture.a_ready_dataset("reviews", &reviews()).await?;
        let id = fixture
            .surfaces()
            .create(DefinitionKind::Metric, &label(), &per_reviewer())
            .await?;
        assert!(
            fixture
                .definitions
                .set_personal(&id, Some(&the_settings()))
                .await?
        );

        Ok(id)
    }

    async fn untouched(fixture: &Fixture, id: &DefinitionId) -> R {
        let stored = fixture.surfaces().read(DefinitionKind::Metric, id).await?;
        assert_eq!(stored.body, per_reviewer());

        Ok(())
    }

    #[tokio::test]
    async fn a_replace_that_drops_the_person_field_is_refused() -> R {
        let fixture = Fixture::new().await;
        let id = personal_metric(&fixture).await?;

        let refused = fixture
            .surfaces()
            .replace(DefinitionKind::Metric, &id, &label(), &per_repository())
            .await;

        let Err(error) = refused else {
            panic!("a replace that drops the person field must be refused");
        };
        assert!(
            matches!(&error, CustomError::Personal(SettingsError::NoPersonField(field)) if field == "reviewer"),
            "{error:?}"
        );
        assert_eq!(
            error.to_string(),
            SettingsError::NoPersonField("reviewer".to_owned()).to_string()
        );
        assert!(error.is_about_the_caller());
        untouched(&fixture, &id).await
    }

    #[tokio::test]
    async fn a_replace_that_removes_the_time_source_is_refused() -> R {
        let fixture = Fixture::new().await;
        let id = personal_metric(&fixture).await?;
        let mut clockless = per_reviewer();
        if let Some(body) = clockless.as_object_mut() {
            body.remove("time");
        }

        let refused = fixture
            .surfaces()
            .replace(DefinitionKind::Metric, &id, &label(), &clockless)
            .await;

        let Err(error) = refused else {
            panic!("a replace that leaves a personal metric without a time source must be refused");
        };
        assert!(matches!(&error, CustomError::Personal(_)), "{error:?}");
        assert!(error.to_string().contains("no time source"), "{error}");
        assert!(error.is_about_the_caller());
        untouched(&fixture, &id).await
    }

    #[tokio::test]
    async fn a_replace_keeps_the_personal_settings() -> R {
        let fixture = Fixture::new().await;
        let id = personal_metric(&fixture).await?;
        let wider = json!({
            "dataset": "reviews",
            "time": { "field": "reviewed_at" },
            "fields": [
                { "field": "reviewer", "type": "string", "as_name": "reviewer" },
                { "field": "comments", "type": "int", "agg": "avg", "as_name": "comments" },
                { "type": "int", "agg": "count", "as_name": "reviews" }
            ],
            "group_by": ["reviewer"]
        });

        fixture
            .surfaces()
            .replace(DefinitionKind::Metric, &id, &label(), &wider)
            .await?;

        let stored = fixture.surfaces().read(DefinitionKind::Metric, &id).await?;
        assert_eq!(stored.body, wider);
        assert_eq!(
            fixture.definitions.personal_of(&id).await?,
            Some(the_settings())
        );

        Ok(())
    }

    #[tokio::test]
    async fn a_proposal_that_drops_the_person_field_is_refused() -> R {
        let fixture = Fixture::new().await;
        let id = personal_metric(&fixture).await?;

        let refused = fixture
            .surfaces()
            .store_proposal(
                Some(Proposed {
                    id: Some(id.as_str().to_owned()),
                    name: "Comments".to_owned(),
                    body: per_repository(),
                }),
                Vec::new(),
                None,
            )
            .await;

        assert!(
            matches!(
                &refused,
                Err(ProposalError::Refused(CustomError::Personal(SettingsError::NoPersonField(field))))
                    if field == "reviewer"
            ),
            "{refused:?}"
        );
        untouched(&fixture, &id).await
    }
}

#[tokio::test]
async fn a_widget_is_stored_with_its_description_trimmed() -> R {
    use crate::v3::domain::definition::Definitions as _;

    let fixture = Fixture::new().await;
    let surfaces = fixture.surfaces();
    let label = DefinitionLabel::parse("Commits")?;
    let metric = surfaces
        .create(DefinitionKind::Metric, &label, &metric_body())
        .await?;
    let widget = |description: &str| {
        json!({
            "type": "stat", "metric": metric.as_str(), "value": "total",
            "description": description
        })
    };
    let description_of = |stored: Option<crate::v3::domain::definition::StoredDefinition>| {
        stored.and_then(|stored| stored.body.get("description").cloned())
    };

    let id = surfaces
        .create(
            DefinitionKind::Widget,
            &label,
            &widget("  Merge commits excluded "),
        )
        .await?;
    let created = description_of(
        fixture
            .definitions
            .read(DefinitionKind::Widget, &id)
            .await?,
    );
    surfaces
        .replace(
            DefinitionKind::Widget,
            &id,
            &label,
            &widget(" Bots excluded  "),
        )
        .await?;
    let replaced = description_of(
        fixture
            .definitions
            .read(DefinitionKind::Widget, &id)
            .await?,
    );

    assert_eq!(created, Some(json!("Merge commits excluded")));
    assert_eq!(replaced, Some(json!("Bots excluded")));

    Ok(())
}

mod replacing_a_drawn_metric {
    use super::*;
    use crate::v3::domain::kinds::widget::WidgetError;

    const METRIC: &str = "opened";
    const CHART: &str = "opened-compared";

    fn opened(fields: &serde_json::Value, group_by: &[&str]) -> serde_json::Value {
        json!({
            "dataset": "pull_requests",
            "time": {"field": "opened_at"},
            "fields": fields,
            "group_by": group_by
        })
    }

    fn per_period() -> serde_json::Value {
        opened(
            &json!([{"field": "pull_request", "type": "int", "agg": "count", "as_name": "opened"}]),
            &[],
        )
    }

    fn per_pull_request() -> serde_json::Value {
        opened(
            &json!([
                {"field": "pull_request", "type": "int", "as_name": "pull_request"},
                {"field": "pull_request", "type": "int", "agg": "count", "as_name": "opened"}
            ]),
            &["pull_request"],
        )
    }

    fn compared() -> serde_json::Value {
        json!({"type": "line", "metric": METRIC, "x": "bucket", "y": "opened", "compare": true})
    }

    async fn replaced(fixture: &Fixture, body: &serde_json::Value) -> Result<(), CustomError> {
        fixture
            .surfaces()
            .replace(
                DefinitionKind::Metric,
                &name(METRIC),
                &DefinitionLabel::of_id(&name(METRIC)),
                body,
            )
            .await
    }

    async fn stored_body(fixture: &Fixture) -> Result<serde_json::Value, Box<dyn Error>> {
        Ok(fixture
            .surfaces()
            .read(DefinitionKind::Metric, &name(METRIC))
            .await?
            .body)
    }

    #[tokio::test]
    async fn an_edit_that_breaks_a_widget_drawing_the_metric_is_refused_and_names_the_widget() -> R
    {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();
        surfaces
            .stored_as(DefinitionKind::Metric, &name(METRIC), &per_period())
            .await?;
        surfaces
            .stored_as(DefinitionKind::Widget, &name(CHART), &compared())
            .await?;

        let refused = replaced(&fixture, &per_pull_request()).await;

        let Err(error) = refused else {
            panic!("a group_by under a compared chart must be refused");
        };
        assert!(
            matches!(
                &error,
                CustomError::BreaksWidget { widget, rule: WidgetError::CompareOfManyRows(_) }
                    if widget == CHART
            ),
            "{error:?}"
        );
        assert!(error.to_string().contains(CHART), "{error}");
        assert!(error.is_about_the_caller());
        assert_eq!(stored_body(&fixture).await?, per_period());

        Ok(())
    }

    #[tokio::test]
    async fn an_edit_that_breaks_the_detail_of_a_widget_is_refused() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();
        surfaces
            .stored_as(
                DefinitionKind::Metric,
                &name("by-pull-request"),
                &per_pull_request(),
            )
            .await?;
        surfaces
            .stored_as(DefinitionKind::Metric, &name(METRIC), &per_pull_request())
            .await?;
        surfaces
            .stored_as(
                DefinitionKind::Widget,
                &name("drilled"),
                &json!({
                    "type": "bar", "metric": "by-pull-request", "x": "pull_request",
                    "y": "opened", "detail": METRIC
                }),
            )
            .await?;

        let refused = replaced(&fixture, &per_period()).await;

        assert!(
            matches!(
                &refused,
                Err(CustomError::BreaksWidget { widget, rule: WidgetError::DetailLacksColumn { .. } })
                    if widget == "drilled"
            ),
            "{refused:?}"
        );

        Ok(())
    }

    #[tokio::test]
    async fn an_edit_that_keeps_the_rules_of_every_widget_is_stored() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();
        surfaces
            .stored_as(DefinitionKind::Metric, &name(METRIC), &per_period())
            .await?;
        surfaces
            .stored_as(DefinitionKind::Widget, &name(CHART), &compared())
            .await?;
        let labelled = opened(
            &json!([{
                "field": "pull_request", "type": "int", "agg": "count", "as_name": "opened",
                "label": "Opened"
            }]),
            &[],
        );

        replaced(&fixture, &labelled).await?;

        assert_eq!(stored_body(&fixture).await?, labelled);

        Ok(())
    }

    #[tokio::test]
    async fn a_widget_broken_before_the_edit_does_not_block_it() -> R {
        let fixture = Fixture::new().await;
        let surfaces = fixture.surfaces();
        surfaces
            .stored_as(DefinitionKind::Metric, &name(METRIC), &per_pull_request())
            .await?;
        fixture
            .definitions
            .seed(DefinitionKind::Widget, &name(CHART), &compared())
            .await?;
        let mut renamed = per_pull_request();
        renamed["fields"][0]["label"] = json!("Pull request");

        replaced(&fixture, &renamed).await?;

        assert_eq!(stored_body(&fixture).await?, renamed);

        Ok(())
    }
}
