use serde_json::{Value, json};

use crate::domain::query::metric_query::{
    CompiledQuery, FilterBind, MetricQuery, MetricQueryError, People, TableEngine,
};
use crate::domain::query::time_window::{RequestedRange, Window};

fn query(body: Value) -> MetricQuery {
    serde_json::from_value(body).unwrap_or_else(|error| panic!("the metric parses: {error}"))
}

fn compile(metric: &MetricQuery) -> Result<CompiledQuery, MetricQueryError> {
    metric.compile_window(
        &People::new("identity"),
        &Window::legacy(),
        TableEngine::MergeTree,
        None,
    )
}

fn per_repo(extra_fields: &[Value], top: &Value) -> MetricQuery {
    let mut fields = vec![
        json!({ "column": "repo", "type": "string", "as_name": "repo" }),
        json!({ "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" }),
    ];
    fields.extend(extra_fields.iter().cloned());

    query(json!({
        "table": "commits",
        "fields": fields,
        "group_by": ["repo"],
        "top": top
    }))
}

#[test]
fn a_field_that_does_not_fold_is_refused_only_when_the_rest_folds_into_one_group() {
    let unfolding = [
        json!({ "column": "hours", "type": "float", "agg": "avg", "as_name": "hours" }),
        json!({
            "column": "author", "type": "string", "agg": "count_distinct", "as_name": "authors"
        }),
        json!({
            "column": "hours", "type": "float", "agg": "percentile", "p": 0.5,
            "as_name": "median_hours"
        }),
    ];

    for field in unfolding {
        let name = field["as_name"].as_str().unwrap_or_default().to_owned();

        let folded = compile(&per_repo(
            std::slice::from_ref(&field),
            &json!({ "by": "lines", "n": 3, "other": true }),
        ));
        let dropped = compile(&per_repo(
            &[field],
            &json!({ "by": "lines", "n": 3, "other": false }),
        ));

        assert!(
            matches!(&folded, Err(MetricQueryError::TopUnfolded(refused)) if *refused == name),
            "the rest of `{name}` is not calculated from the values of its groups: {folded:?}"
        );
        assert!(
            dropped.is_ok(),
            "`{name}` without the rest group: {dropped:?}"
        );
    }
}

#[test]
fn a_last_value_does_not_fold_into_the_rest_group() {
    let mut body = json!({
        "table": "commits",
        "time": { "column": "committed_at" },
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" },
            { "column": "hours", "type": "float", "agg": "last", "as_name": "latest_hours" }
        ],
        "group_by": ["repo"],
        "top": { "by": "lines", "n": 3, "other": true }
    });

    let folded = compile(&query(body.clone()));
    body["top"]["other"] = json!(false);
    let dropped = compile(&query(body));

    assert!(
        matches!(&folded, Err(MetricQueryError::TopUnfolded(refused)) if refused == "latest_hours"),
        "{folded:?}"
    );
    assert!(dropped.is_ok(), "{dropped:?}");
}

#[test]
fn every_field_that_folds_is_accepted_beside_the_rest_group() {
    let folding = [
        json!({ "agg": "count", "type": "int", "as_name": "commits" }),
        json!({ "column": "hours", "type": "float", "agg": "min", "as_name": "fastest" }),
        json!({ "column": "hours", "type": "float", "agg": "max", "as_name": "slowest" }),
        json!({ "type": "float", "as_name": "lines_per_commit", "divide": ["lines", "commits"] }),
    ];

    let sql = compile(&per_repo(
        &folding,
        &json!({ "by": "lines", "n": 3, "other": true }),
    ))
    .unwrap_or_else(|error| panic!("the metric compiles: {error}"))
    .sql()
    .to_owned();

    for folded in [
        "sum(`lines`) AS `lines`",
        "sum(`commits`) AS `commits`",
        "min(`fastest`) AS `fastest`",
        "max(`slowest`) AS `slowest`",
        "(`lines` / nullIf(`commits`, 0)) AS `lines_per_commit`",
    ] {
        assert!(sql.contains(folded), "should fold as {folded}: {sql}");
    }
}

#[test]
fn the_rest_group_answers_a_divide_in_cents_in_whole_units_as_each_kept_group_does() {
    let fee_per_commit = json!({
        "type": "float", "as_name": "fee_per_commit", "divide": ["fee_cents", "commits"],
        "money": { "currency": "USD", "cents": true }
    });
    let fields = [
        json!({ "column": "fee", "type": "int", "agg": "sum", "as_name": "fee_cents" }),
        json!({ "agg": "count", "type": "int", "as_name": "commits" }),
        fee_per_commit,
    ];

    let sql = compile(&per_repo(
        &fields,
        &json!({ "by": "lines", "n": 3, "other": true }),
    ))
    .unwrap_or_else(|error| panic!("the metric compiles: {error}"))
    .sql()
    .to_owned();

    assert_eq!(
        sql.matches("((`fee_cents` / nullIf(`commits`, 0)) / 100) AS `fee_per_commit`")
            .count(),
        2,
        "the kept groups and the rest each divide the cents once: {sql}"
    );
}

#[test]
fn only_a_count_or_a_sum_ranks_the_groups() {
    let unranking = [
        json!({ "column": "hours", "type": "float", "agg": "avg", "as_name": "hours" }),
        json!({
            "column": "author", "type": "string", "agg": "count_distinct", "as_name": "authors"
        }),
        json!({
            "column": "hours", "type": "float", "agg": "percentile", "p": 0.5,
            "as_name": "median_hours"
        }),
    ];

    for by in ["hours", "authors", "median_hours", "repo", "missing"] {
        let compiled = compile(&per_repo(&unranking, &json!({ "by": by, "n": 3 })));

        assert!(
            matches!(&compiled, Err(MetricQueryError::TopBy(name)) if name == by),
            "should refuse to rank by `{by}`: {compiled:?}"
        );
    }
}

#[test]
fn a_metric_needs_a_group_other_than_the_bucket_to_rank() {
    for group_by in [json!([]), json!(["bucket"])] {
        let metric = query(json!({
            "table": "commits",
            "time": { "column": "committed_at" },
            "fields": [{ "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" }],
            "group_by": group_by,
            "top": { "by": "lines", "n": 3 }
        }));

        let compiled = compile(&metric);

        assert!(
            matches!(compiled, Err(MetricQueryError::TopUngrouped)),
            "should refuse group_by {group_by}: {compiled:?}"
        );
    }
}

#[test]
fn a_numeric_group_cannot_fold_into_a_named_group() {
    let by_year = |other: bool| {
        query(json!({
            "table": "commits",
            "fields": [
                { "column": "year", "type": "int", "as_name": "year" },
                { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
            ],
            "group_by": ["year"],
            "top": { "by": "lines", "n": 3, "other": other }
        }))
    };

    let folded = compile(&by_year(true));
    let dropped = compile(&by_year(false));

    assert!(
        matches!(&folded, Err(MetricQueryError::TopOtherOfNonText(name)) if name == "year"),
        "{folded:?}"
    );
    assert!(dropped.is_ok(), "{dropped:?}");
}

#[test]
fn the_name_of_the_folded_group_is_bound_and_never_spliced_into_the_sql() {
    let label = "Rest' OR 1 = 1 --";
    let compiled = compile(&per_repo(
        &[],
        &json!({ "by": "lines", "n": 3, "other": label }),
    ))
    .unwrap_or_else(|error| panic!("the metric compiles: {error}"));

    assert!(!compiled.sql().contains("Rest"), "{}", compiled.sql());
    assert!(
        matches!(compiled.binds().first(), Some(FilterBind::Str(bound)) if bound == label),
        "the first placeholder of the text takes the name: {:?}",
        compiled.binds()
    );
}

#[test]
fn an_authored_limit_still_cuts_the_ranked_rows() {
    let limited = query(json!({
        "table": "commits",
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
        ],
        "group_by": ["repo"],
        "limit": 2,
        "top": { "by": "lines", "n": 3, "other": true }
    }));
    let unlimited = per_repo(&[], &json!({ "by": "lines", "n": 3, "other": true }));

    let limited_sql = compile(&limited)
        .unwrap_or_else(|error| panic!("the metric compiles: {error}"))
        .sql()
        .to_owned();
    let unlimited_sql = compile(&unlimited)
        .unwrap_or_else(|error| panic!("the metric compiles: {error}"))
        .sql()
        .to_owned();

    assert!(limited_sql.ends_with(" LIMIT 2"), "{limited_sql}");
    assert!(unlimited_sql.ends_with(" LIMIT 1000"), "{unlimited_sql}");
}

#[test]
fn top_takes_a_positive_count_and_a_short_name_and_nothing_else() {
    let refused = [
        json!({ "by": "lines", "n": 0 }),
        json!({ "by": "lines", "n": -1 }),
        json!({ "by": "lines", "n": 3, "other": "" }),
        json!({ "by": "lines", "n": 3, "other": "  " }),
        json!({ "by": "lines", "n": 3, "other": "x".repeat(65) }),
        json!({ "by": "lines", "n": 3, "other": 1 }),
        json!({ "by": "lines", "n": 3, "rest": true }),
        json!({ "n": 3 }),
    ];

    let parsed = |top: &Value| {
        serde_json::from_value::<MetricQuery>(json!({
            "table": "commits",
            "fields": [{ "column": "repo", "type": "string", "as_name": "repo" }],
            "group_by": ["repo"],
            "top": top
        }))
    };

    for top in refused {
        assert!(parsed(&top).is_err(), "should refuse: {top}");
    }
    for top in [
        json!({ "by": "lines", "n": 3 }),
        json!({ "by": "lines", "n": 3, "other": null }),
        json!({ "by": "lines", "n": 3, "other": false }),
        json!({ "by": "lines", "n": 3, "other": true }),
        json!({ "by": "lines", "n": 3, "other": "x".repeat(64) }),
    ] {
        assert!(parsed(&top).is_ok(), "should admit: {top}");
    }
}

#[test]
fn a_null_rest_leaves_the_rest_out_as_an_absent_one_does() {
    let absent = compile(&per_repo(&[], &json!({ "by": "lines", "n": 3 })))
        .unwrap_or_else(|error| panic!("the metric compiles: {error}"));
    let null = compile(&per_repo(
        &[],
        &json!({ "by": "lines", "n": 3, "other": null }),
    ))
    .unwrap_or_else(|error| panic!("the metric compiles: {error}"));

    assert_eq!(null.sql(), absent.sql());
    assert!(null.binds().is_empty(), "{:?}", null.binds());
}

#[test]
fn the_name_of_the_folded_group_binds_ahead_of_every_other_value() {
    let metric = query(json!({
        "table": "commits",
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines",
              "when": [{ "column": "kind", "type": "string", "op": "eq", "value": "code" }] }
        ],
        "group_by": ["repo"],
        "filters": [{ "column": "state", "type": "string", "op": "eq", "value": "merged" }],
        "top": { "by": "lines", "n": 3, "other": "Rest" }
    }));

    let compiled = compile(&metric).unwrap_or_else(|error| panic!("the metric compiles: {error}"));
    let bound: Vec<String> = compiled
        .binds()
        .iter()
        .map(|bind| match bind {
            FilterBind::Str(text) => text.clone(),
            other => format!("{other:?}"),
        })
        .collect();

    assert_eq!(
        bound,
        ["Rest", "code", "merged"],
        "the binds follow the text: {}",
        compiled.sql()
    );
    assert_eq!(compiled.sql().matches('?').count(), bound.len());
}

#[test]
fn a_kept_group_and_the_folded_rest_never_share_a_row() {
    let compiled = compile(&per_repo(
        &[],
        &json!({ "by": "lines", "n": 3, "other": true }),
    ))
    .unwrap_or_else(|error| panic!("the metric compiles: {error}"));

    let folded_by = compiled
        .sql()
        .rsplit_once("GROUP BY ")
        .map(|(_, keys)| keys.to_owned());

    assert_eq!(
        folded_by.as_deref(),
        Some("`__place`)) ORDER BY `__place` LIMIT 1000"),
        "rows fold by their place, so a group named like the rest keeps its own row: {}",
        compiled.sql()
    );
}

fn per_repo_daily(top: &Value, limit: Option<u32>) -> CompiledQuery {
    let mut body = json!({
        "table": "commits",
        "time": { "column": "committed_at" },
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
        ],
        "group_by": ["repo"],
        "top": top
    });
    if let Some(limit) = limit {
        body["limit"] = json!(limit);
    }
    let window = RequestedRange::parse("2026-09-01/2026-09-04")
        .and_then(|range| range.resolve(chrono::Utc::now()))
        .unwrap_or_else(|error| panic!("the range resolves: {error}"));

    query(body)
        .compile_window(
            &People::new("identity"),
            &window,
            TableEngine::MergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("the metric compiles: {error}"))
}

#[test]
fn the_groups_rank_before_the_fill_so_it_fills_only_the_kept_places() {
    let sql = per_repo_daily(&json!({ "by": "lines", "n": 3, "other": true }), None)
        .sql()
        .to_owned();

    let fill = sql
        .find("WITH FILL")
        .unwrap_or_else(|| panic!("a bucketed run fills: {sql}"));
    let ranking = sql
        .find("dense_rank() OVER (ORDER BY `__total` DESC")
        .unwrap_or_else(|| panic!("the groups rank: {sql}"));
    assert!(ranking < fill, "the fill wraps the ranked rows: {sql}");
    assert!(
        sql.contains("ORDER BY `__place`, `repo`, `bucket` WITH FILL"),
        "each place fills as one series: {sql}"
    );
    assert!(
        sql.ends_with("WHERE `__seen` > 0 ORDER BY `bucket`, `__place` LIMIT 1000"),
        "{sql}"
    );
}

#[test]
fn a_limit_keeps_whole_groups_in_the_order_of_their_rank() {
    let sql = per_repo_daily(&json!({ "by": "lines", "n": 3, "other": true }), Some(6))
        .sql()
        .to_owned();

    assert!(
        sql.contains("dense_rank() OVER (ORDER BY `__place`, `repo`) AS `__series`")
            && sql.contains("WHERE `__series` <= 2 "),
        "3 buckets in a limit of 6 rows keep the 2 highest places whole: {sql}"
    );
}
