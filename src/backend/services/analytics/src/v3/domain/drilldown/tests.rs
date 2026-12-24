use serde_json::json;

use super::cursor::{CursorKey, KeyValue, decode, encode, fingerprint};
use super::order::{OrderKey, is_reserved, presented};
use super::paged::wrap;
use super::*;
use crate::v3::domain::query::metric_query::{
    ColumnKind, FieldLabel, FilterBind, MetricQuery, PersonalRead, QueryScope, RECORD_COLUMN,
    RowIdentity, TWIN_COLUMN, TableEngine, carried_column,
};
use crate::v3::domain::query::time_window::{RequestedRange, Window};

fn column(key: &str, kind: ColumnKind) -> Column {
    Column {
        key: key.to_owned(),
        label: None,
        kind,
        percent: false,
        exact: false,
        unit: None,
        currency: None,
        day: false,
    }
}

fn columns() -> Vec<Column> {
    vec![
        column("day", ColumnKind::Text),
        column("total", ColumnKind::Number),
        column("when", ColumnKind::Date),
    ]
}

fn sort(key: &str, descending: bool) -> Sort {
    Sort {
        key: key.to_owned(),
        descending,
    }
}

fn a_key() -> CursorKey {
    CursorKey {
        flag: false,
        value: KeyValue::Text("2026-09-01".to_owned()),
        ties: vec![
            "2026-09-01".to_owned(),
            "2".to_owned(),
            "2026-09-01 00:00:00".to_owned(),
        ],
    }
}

#[test]
fn the_key_leads_with_the_blank_flag_and_ends_with_every_column_as_text() {
    let order = OrderKey::build(&columns(), &sort("day", false), &RowIdentity::Unkeyed);

    let projection = order.projection();
    assert!(
        projection.contains(
            "toUInt8((isNull(__m.`day`) OR toString(__m.`day`) = '')) AS `__drilldown_flag`"
        ),
        "{projection}"
    );
    assert!(
        projection.contains("ifNull(toString(__m.`day`), '') AS `__drilldown_key`"),
        "{projection}"
    );
    for (index, name) in ["day", "total", "when"].iter().enumerate() {
        assert!(
            projection.contains(&format!(
                "ifNull(toString(__m.`{name}`), '') AS `__drilldown_tie{index}`"
            )),
            "{projection}"
        );
    }
    assert_eq!(
        order.order_by(),
        "`__drilldown_flag` ASC, `__drilldown_key` ASC, `__drilldown_tie0` ASC, \
         `__drilldown_tie1` ASC, `__drilldown_tie2` ASC"
    );
}

#[test]
fn a_number_is_compared_as_a_number_and_a_downward_order_runs_every_element_down() {
    let order = OrderKey::build(&columns(), &sort("total", true), &RowIdentity::Unkeyed);

    let projection = order.projection();
    assert!(
        projection.contains(
            "toUInt8(NOT (isNull(toFloat64OrNull(toString(__m.`total`))) OR NOT \
             isFinite(toFloat64OrNull(toString(__m.`total`))))) AS `__drilldown_flag`"
        ),
        "{projection}"
    );
    assert!(
        projection.contains(
            "ifNotFinite(ifNull(toFloat64OrNull(toString(__m.`total`)), 0), 0) AS `__drilldown_key`"
        ),
        "{projection}"
    );
    assert_eq!(
        order.order_by(),
        "`__drilldown_flag` DESC, `__drilldown_key` DESC, `__drilldown_tie0` DESC, \
         `__drilldown_tie1` DESC, `__drilldown_tie2` DESC"
    );
}

#[test]
fn a_hidden_column_the_query_carries_is_the_last_element_of_the_key() {
    let order = OrderKey::build(&columns(), &sort("day", false), &RowIdentity::Record);

    assert!(
        order.projection().contains(&format!(
            "ifNull(toString(__m.`{RECORD_COLUMN}`), '') AS `__drilldown_tie3`"
        )),
        "{}",
        order.projection()
    );
}

#[test]
fn the_cursor_predicate_binds_the_flag_the_key_and_every_tie_in_tuple_order() {
    let order = OrderKey::build(&columns(), &sort("day", false), &RowIdentity::Unkeyed);
    let mut binds = Vec::new();

    let predicate = order.cursor_predicate(&a_key(), &mut binds);

    assert!(
        predicate.starts_with("tuple(toUInt8((isNull(__m.`day`)"),
        "{predicate}"
    );
    assert!(
        predicate.ends_with(") > tuple(?, ?, ?, ?, ?)"),
        "{predicate}"
    );
    assert!(matches!(
        binds.as_slice(),
        [
            FilterBind::Bool(false),
            FilterBind::Str(_),
            FilterBind::Str(_),
            FilterBind::Str(_),
            FilterBind::Str(_)
        ]
    ));
}

#[test]
fn a_downward_order_resumes_past_the_cursor_with_the_opposite_comparison() {
    let order = OrderKey::build(&columns(), &sort("total", true), &RowIdentity::Unkeyed);
    let key = CursorKey {
        flag: false,
        value: KeyValue::Number(2.0),
        ties: vec![String::new(), String::new(), String::new()],
    };
    let mut binds = Vec::new();

    let predicate = order.cursor_predicate(&key, &mut binds);

    assert!(predicate.contains(") < tuple("), "{predicate}");
    assert!(
        matches!(binds.as_slice(), [FilterBind::Bool(false), FilterBind::Float(value), ..] if (*value - 2.0).abs() < f64::EPSILON)
    );
}

#[test]
fn a_key_that_does_not_fit_the_order_is_refused_before_it_is_bound() {
    let by_text = OrderKey::build(&columns(), &sort("day", false), &RowIdentity::Unkeyed);
    let by_number = OrderKey::build(&columns(), &sort("total", false), &RowIdentity::Unkeyed);
    let ties = |count: usize| vec![String::new(); count];
    let cases = [
        (
            "a number where the order compares text",
            &by_text,
            CursorKey {
                flag: false,
                value: KeyValue::Number(1.0),
                ties: ties(3),
            },
        ),
        (
            "text where the order compares numbers",
            &by_number,
            CursorKey {
                flag: false,
                value: KeyValue::Text("1".to_owned()),
                ties: ties(3),
            },
        ),
        (
            "a number that is not finite",
            &by_number,
            CursorKey {
                flag: false,
                value: KeyValue::Number(f64::NAN),
                ties: ties(3),
            },
        ),
        (
            "too short a tail",
            &by_text,
            CursorKey {
                flag: false,
                value: KeyValue::Text("x".to_owned()),
                ties: ties(2),
            },
        ),
        (
            "too long a tail",
            &by_text,
            CursorKey {
                flag: false,
                value: KeyValue::Text("x".to_owned()),
                ties: ties(4),
            },
        ),
    ];

    for (label, order, key) in cases {
        assert!(
            matches!(order.check(&key), Err(CursorError::Malformed)),
            "should refuse: {label}"
        );
    }
    assert!(by_text.check(&a_key()).is_ok());
}

#[test]
fn the_key_of_a_row_is_read_off_the_cells_the_query_projected() {
    let order = OrderKey::build(&columns(), &sort("total", false), &RowIdentity::Unkeyed);
    let row = json!({
        "day": "2026-09-01", "total": "2", "when": "2026-09-01 00:00:00",
        "__drilldown_flag": 0, "__drilldown_key": 2.0,
        "__drilldown_tie0": "2026-09-01", "__drilldown_tie1": "2", "__drilldown_tie2": "2026-09-01 00:00:00"
    });
    let row = row.as_object().cloned().unwrap_or_default();

    let key = order
        .key_of(&row)
        .unwrap_or_else(|error| panic!("the key reads: {error}"));

    assert!(!key.flag);
    assert!(matches!(key.value, KeyValue::Number(value) if (value - 2.0).abs() < f64::EPSILON));
    assert_eq!(key.ties, vec!["2026-09-01", "2", "2026-09-01 00:00:00"]);
}

#[test]
fn a_row_is_presented_without_the_working_cells_and_with_its_numbers_as_numbers() {
    let row = json!({
        "day": "2026-09-01", "total": "2", "when": "2026-09-01 00:00:00",
        "__drilldown_flag": 0, "__drilldown_key": "2026-09-01",
        "__drilldown_tie0": "x", "__drilldown_tie1": "2", "__drilldown_tie2": "x",
        "__drilldown_record": "0193"
    });
    let row = row.as_object().cloned().unwrap_or_default();

    let shown = presented(row, &columns(), &RowIdentity::Record);

    assert_eq!(
        serde_json::Value::Object(shown),
        json!({ "day": "2026-09-01", "total": 2, "when": "2026-09-01 00:00:00" })
    );
}

#[test]
fn a_whole_number_above_i64_keeps_every_digit_when_presented() {
    let row = json!({ "day": "2026-09-01", "total": "18446744073709551615" });
    let row = row.as_object().cloned().unwrap_or_default();

    let shown = presented(row, &columns(), &RowIdentity::Unkeyed);

    assert_eq!(
        shown.get("total"),
        Some(&serde_json::Value::Number(u64::MAX.into()))
    );
}

#[test]
fn a_number_whose_text_is_not_finite_is_presented_as_null() {
    for (text, expected) in [
        ("inf", serde_json::Value::Null),
        ("-inf", serde_json::Value::Null),
        ("nan", serde_json::Value::Null),
        ("1.5", json!(1.5)),
    ] {
        let row = json!({ "day": "2026-09-01", "total": text });
        let row = row.as_object().cloned().unwrap_or_default();

        let shown = presented(row, &columns(), &RowIdentity::Unkeyed);

        assert_eq!(
            shown.get("total"),
            Some(&expected),
            "should present {text:?}"
        );
    }
}

#[test]
fn the_names_the_wrapper_writes_are_kept_from_a_metrics_columns() {
    for (name, reserved) in [
        ("__drilldown_flag", true),
        ("__drilldown_key", true),
        ("__drilldown_tie7", true),
        (RECORD_COLUMN, true),
        (TWIN_COLUMN, true),
        ("day", false),
        ("__mine", false),
    ] {
        assert_eq!(is_reserved(name), reserved, "{name}");
    }
}

#[test]
fn a_cursor_survives_the_round_trip_and_refuses_what_it_did_not_issue() {
    let written = encode("fp", "snap", &Window::legacy(), a_key());

    let envelope = decode(&written).unwrap_or_else(|error| panic!("decodes: {error}"));
    assert_eq!(envelope.fingerprint, "fp");
    assert_eq!(envelope.snapshot, "snap");
    assert_eq!(envelope.window, Window::legacy());
    assert_eq!(envelope.key.ties, a_key().ties);

    assert!(matches!(decode("not base64!"), Err(CursorError::Malformed)));

    let other_version = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        json!({ "version": 99, "fingerprint": "fp", "snapshot": "", "window": "Unwindowed", "key": { "flag": false, "value": "x", "ties": [] } }).to_string(),
    );
    assert!(matches!(decode(&other_version), Err(CursorError::Version)));
}

struct Bound {
    name: &'static str,
    body: serde_json::Value,
    range: &'static str,
    bucket: Option<bool>,
    window: Window,
    sort: Sort,
    columns: Vec<Column>,
}

impl Bound {
    fn digest(&self) -> String {
        fingerprint(&(
            self.name,
            &self.body,
            Some(self.range),
            self.bucket,
            &self.window,
            &self.sort,
            &self.columns,
        ))
    }
}

fn a_bound_page() -> Bound {
    Bound {
        name: "m",
        body: json!({ "table": "events", "fields": [] }),
        range: "P30D",
        bucket: None,
        window: Window::legacy(),
        sort: sort("day", false),
        columns: columns(),
    }
}

#[test]
fn the_fingerprint_moves_with_anything_a_page_is_bound_to() {
    let base = a_bound_page().digest();
    assert_eq!(base, a_bound_page().digest());

    let unbounded = RequestedRange::AllTime
        .resolve(chrono::DateTime::UNIX_EPOCH)
        .unwrap_or_else(|error| panic!("an unbounded range resolves: {error}"))
        .unbucketed();
    let cases = [
        (
            "the metric's name",
            Bound {
                name: "n",
                ..a_bound_page()
            },
        ),
        (
            "the metric's body",
            Bound {
                body: json!({ "table": "other", "fields": [] }),
                ..a_bound_page()
            },
        ),
        (
            "the range as written",
            Bound {
                range: "P7D",
                ..a_bound_page()
            },
        ),
        (
            "the bucketing",
            Bound {
                bucket: Some(false),
                ..a_bound_page()
            },
        ),
        (
            "the window as resolved",
            Bound {
                window: unbounded,
                ..a_bound_page()
            },
        ),
        (
            "the order",
            Bound {
                sort: sort("day", true),
                ..a_bound_page()
            },
        ),
        (
            "the columns",
            Bound {
                columns: columns().drain(..1).collect(),
                ..a_bound_page()
            },
        ),
    ];
    for (label, other) in cases {
        assert_ne!(base, other.digest(), "should differ: {label}");
    }
}

#[test]
fn a_page_asked_for_in_no_order_takes_the_metrics_own_or_the_first_column() {
    let own = ("total".to_owned(), true);

    assert_eq!(default_sort(Some(&own), &columns()), sort("total", true));
    assert_eq!(default_sort(None, &columns()), sort("day", false));

    let gone = ("elsewhere".to_owned(), true);
    assert_eq!(default_sort(Some(&gone), &columns()), sort("day", false));
}

#[test]
fn a_record_page_runs_newest_first_else_in_the_drilldown_order() {
    let mut clocked = columns();
    clocked.insert(0, column("time", ColumnKind::Date));
    let own = Some(("total", false));

    assert_eq!(records::newest_first(own, &clocked), sort("time", true));
    assert_eq!(records::newest_first(own, &columns()), sort("total", false));
    assert_eq!(records::newest_first(None, &columns()), sort("day", false));
}

fn compiled(value: serde_json::Value) -> crate::v3::domain::query::metric_query::CompiledQuery {
    carrying(value, &[])
}

fn carrying(
    value: serde_json::Value,
    carried: &[&str],
) -> crate::v3::domain::query::metric_query::CompiledQuery {
    let metric: MetricQuery =
        serde_json::from_value(value).unwrap_or_else(|error| panic!("valid metric: {error}"));

    metric
        .compile_paged(
            &QueryScope::test(),
            &Window::legacy(),
            TableEngine::Other,
            None,
            carried,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"))
}

fn grouped_over_a_table() -> crate::v3::domain::query::metric_query::CompiledQuery {
    compiled(json!({
        "table": "events",
        "fields": [
            { "column": "day", "type": "string", "as_name": "day" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "total" }
        ],
        "group_by": ["day"],
        "filters": [{ "column": "repo", "type": "string", "op": "eq", "value": "app" }]
    }))
}

#[test]
fn the_wrapper_reads_the_metric_as_a_subquery_and_asks_one_row_past_the_page() {
    let inner = grouped_over_a_table();
    let order = OrderKey::build(&columns()[..2], &sort("day", false), inner.identity());

    let (sql, binds) = wrap(&inner, &order, &[], None, None, 2, &columns()[..2]);

    assert!(sql.starts_with("SELECT __m.*, "), "{sql}");
    assert!(sql.contains(" FROM (SELECT "), "{sql}");
    assert!(
        sql.contains(
            ") AS __m ORDER BY `__drilldown_flag` ASC, `__drilldown_key` ASC, \
             `__drilldown_tie0` ASC, `__drilldown_tie1` ASC LIMIT 3"
        ),
        "{sql}"
    );
    assert!(!sql.contains(" WHERE tuple("), "{sql}");
    assert!(matches!(binds.as_slice(), [FilterBind::Str(repo)] if repo == "app"));
}

#[test]
fn a_resumed_page_binds_the_metrics_own_values_before_the_cursors() {
    let inner = grouped_over_a_table();
    let order = OrderKey::build(&columns()[..2], &sort("day", false), inner.identity());
    let key = CursorKey {
        flag: false,
        value: KeyValue::Text("2026-09-01".to_owned()),
        ties: vec!["2026-09-01".to_owned(), "2".to_owned()],
    };

    let (sql, binds) = wrap(&inner, &order, &[], None, Some(&key), 2, &columns()[..2]);

    assert!(sql.contains(") AS __m WHERE tuple("), "{sql}");
    assert!(matches!(
        binds.as_slice(),
        [FilterBind::Str(repo), FilterBind::Bool(false), FilterBind::Str(day), FilterBind::Str(tie), FilterBind::Str(total)]
            if repo == "app" && day == "2026-09-01" && tie == "2026-09-01" && total == "2"
    ));
}

#[test]
fn a_search_is_one_predicate_over_each_shown_column_bound_before_the_cursor() {
    let inner = grouped_over_a_table();
    let order = OrderKey::build(&columns()[..2], &sort("day", false), inner.identity());
    let key = CursorKey {
        flag: false,
        value: KeyValue::Text("2026-09-01".to_owned()),
        ties: vec!["2026-09-01".to_owned(), "2".to_owned()],
    };

    let (sql, binds) = wrap(
        &inner,
        &order,
        &[],
        Some("Fix"),
        Some(&key),
        2,
        &columns()[..2],
    );

    assert!(
        sql.contains(
            ") AS __m WHERE (positionCaseInsensitiveUTF8(ifNull(toString(__m.`day`), ''), ?) > 0 \
             OR positionCaseInsensitiveUTF8(ifNull(toString(__m.`total`), ''), ?) > 0) \
             AND tuple("
        ),
        "{sql}"
    );
    assert!(
        matches!(
            binds.as_slice(),
            [FilterBind::Str(repo), FilterBind::Str(day), FilterBind::Str(total), FilterBind::Bool(false), ..]
                if repo == "app" && day == "Fix" && total == "Fix"
        ),
        "{binds:?}"
    );
}

#[test]
fn a_read_with_no_search_has_no_search_predicate() {
    let inner = grouped_over_a_table();
    let order = OrderKey::build(&columns()[..2], &sort("day", false), inner.identity());

    let (sql, _) = wrap(&inner, &order, &[], None, None, 2, &columns()[..2]);

    assert!(!sql.contains("positionCaseInsensitiveUTF8"), "{sql}");
}

#[test]
fn the_fingerprint_of_a_record_page_moves_with_its_search_but_not_with_its_case() {
    use crate::v3::domain::personal::{Direction, MetricFormat, PersonalMetric, PersonalSettings};

    let held = PersonalMetric {
        id: "lines_merged".to_owned(),
        name: "Lines merged".to_owned(),
        settings: PersonalSettings {
            person_field: "author".to_owned(),
            value_field: "lines".to_owned(),
            unit: None,
            format: MetricFormat::Number,
            direction: Direction::HigherIsBetter,
            description: "Lines merged in the period".to_owned(),
            record_columns: None,
        },
        body: json!({ "table": "events", "fields": [] }),
    };
    let digest = |search: Option<&str>| {
        let asked = Records {
            person: crate::v3::domain::access::PersonId::new(uuid::Uuid::from_u128(1)),
            window: Window::legacy(),
            search: search.map(str::to_owned),
            cursor: None,
            limit: 2,
        };

        records::bound_to(&held, &asked, &sort("day", false), &columns())
    };

    assert_ne!(digest(None), digest(Some("fix")));
    assert_ne!(digest(Some("fix")), digest(Some("fax")));
    assert_eq!(digest(Some("fix")), digest(Some("FIX")));
}

#[test]
fn a_plain_read_over_a_table_numbers_its_twins_in_a_layer_of_its_own() {
    let inner = compiled(json!({
        "table": "events",
        "fields": [
            { "column": "day", "type": "string", "as_name": "day" },
            { "column": "lines", "type": "int", "as_name": "total" }
        ]
    }));
    assert_eq!(inner.identity().columns(), [TWIN_COLUMN]);
    let order = OrderKey::build(&columns()[..2], &sort("day", false), inner.identity());

    let (sql, _) = wrap(&inner, &order, &[], None, None, 100, &columns()[..2]);

    assert!(
        sql.contains(
            "FROM (SELECT __i.*, row_number() OVER (PARTITION BY \
             ifNull(toString(__i.`day`), ''), ifNull(toString(__i.`total`), '') \
             ORDER BY isNull(__i.`day`), isNull(__i.`total`)) \
             AS `__drilldown_twin` FROM (SELECT "
        ),
        "{sql}"
    );
    assert!(sql.contains(") AS __i) AS __m ORDER BY"), "{sql}");
    assert!(
        sql.contains("ifNull(toString(__m.`__drilldown_twin`), '') AS `__drilldown_tie2`"),
        "{sql}"
    );

    let grouped = grouped_over_a_table();
    assert_eq!(grouped.identity(), &RowIdentity::Unkeyed);
}

#[test]
fn rows_the_cursor_compares_as_the_same_text_are_numbered_as_twins_in_a_stable_order() {
    let inner = compiled(json!({
        "table": "events",
        "fields": [
            { "column": "day", "type": "string", "as_name": "day" },
            { "column": "lines", "type": "int", "as_name": "total" }
        ]
    }));
    let order = OrderKey::build(&columns()[..2], &sort("day", false), inner.identity());

    let (sql, _) = wrap(&inner, &order, &[], None, None, 100, &columns()[..2]);

    let window = &sql[sql.find("PARTITION BY").unwrap_or_default()..];
    let (partition, numbered) = window.split_once(" ORDER BY ").unwrap_or((window, ""));
    for (index, name) in ["day", "total"].into_iter().enumerate() {
        let compared = format!("ifNull(toString(__m.`{name}`), '') AS `__drilldown_tie{index}`");
        let counted = format!("ifNull(toString(__i.`{name}`), '')");
        assert!(
            sql.contains(&compared),
            "the cursor compares `{name}` as text: {sql}"
        );
        assert!(
            partition.contains(&counted),
            "a null and an empty `{name}` share one count of twins: {sql}"
        );
    }
    assert!(
        numbered.starts_with(&format!(
            "isNull(__i.`day`), isNull(__i.`total`)) AS `{TWIN_COLUMN}`"
        )),
        "a null and an empty value take the same twin number on every read: {sql}"
    );
}

#[test]
fn a_plain_read_carries_record_keys_that_order_and_number_its_rows_but_stay_hidden() {
    let inner = carrying(
        json!({
            "table": "events",
            "fields": [
                { "column": "day", "type": "string", "as_name": "day" },
                { "column": "lines", "type": "int", "as_name": "total" }
            ]
        }),
        &["insight_source_id", "commit_hash"],
    );
    let source = carried_column("insight_source_id");
    let hash = carried_column("commit_hash");
    assert_eq!(
        inner.identity().columns(),
        [source.as_str(), hash.as_str(), TWIN_COLUMN]
    );
    assert!(
        inner
            .sql()
            .contains(&format!("toString(`commit_hash`) AS `{hash}`")),
        "{}",
        inner.sql()
    );
    let order = OrderKey::build(&columns()[..2], &sort("day", false), inner.identity());

    let (sql, _) = wrap(&inner, &order, &[], None, None, 100, &columns()[..2]);

    assert!(
        sql.contains(&format!(
            "ifNull(toString(__i.`{source}`), ''), ifNull(toString(__i.`{hash}`), '') \
             ORDER BY isNull(__i.`day`), isNull(__i.`total`), isNull(__i.`{source}`), \
             isNull(__i.`{hash}`)) AS `{TWIN_COLUMN}`"
        )),
        "{sql}"
    );
    assert!(
        sql.contains(&format!(
            "ifNull(toString(__m.`{hash}`), '') AS `__drilldown_tie3`"
        )),
        "{sql}"
    );
    assert!(is_reserved(&hash));
}

#[test]
fn a_read_that_joins_a_person_carries_the_keys_of_its_own_table() {
    let inner = carrying(
        json!({
            "table": "silver.class_git_commits",
            "fields": [
                { "column": "author_email", "type": "string", "as_name": "author", "person": "email" },
                { "column": "message", "type": "string", "as_name": "title" }
            ]
        }),
        &["commit_hash"],
    );

    assert!(
        inner.sql().contains(&format!(
            "toString(`__f`.`commit_hash`) AS `{}`",
            carried_column("commit_hash")
        )),
        "{}",
        inner.sql()
    );
}

#[test]
fn a_grouped_read_carries_no_record_keys() {
    let grouped = carrying(
        json!({
            "table": "events",
            "fields": [
                { "column": "day", "type": "string", "as_name": "day" },
                { "column": "lines", "type": "int", "agg": "sum", "as_name": "total" }
            ],
            "group_by": ["day"]
        }),
        &["insight_source_id"],
    );

    assert_eq!(grouped.identity(), &RowIdentity::Unkeyed);
    assert!(
        !grouped.sql().contains(&carried_column("insight_source_id")),
        "{}",
        grouped.sql()
    );
}

fn configured_links() -> RecordLinks {
    use insight_external_sources::{
        ExternalSourceConfig, ExternalSourceProvider, ExternalSourceRegistry,
    };

    let source = |id: &str, provider, web_base_url: &str| ExternalSourceConfig {
        id: id.to_owned(),
        provider,
        web_base_url: web_base_url.to_owned(),
    };
    let sources = ExternalSourceRegistry::new(&[
        source(
            "source-a",
            ExternalSourceProvider::Github,
            "https://git.example.com",
        ),
        source(
            "tracker-a",
            ExternalSourceProvider::Youtrack,
            "https://tracker.example.com",
        ),
    ])
    .unwrap_or_else(|error| panic!("the sources must be valid: {error}"));

    RecordLinks::new(sources, "insight")
}

fn counted_by_person(table: &str) -> MetricQuery {
    serde_json::from_value(json!({
        "table": table,
        "time": { "column": "happened_at", "type": "datetime" },
        "fields": [
            { "column": "person_email", "type": "string", "as_name": "person", "person": "email" },
            { "agg": "count", "type": "int", "as_name": "records" }
        ],
        "group_by": ["person"]
    }))
    .unwrap_or_else(|error| panic!("valid metric: {error}"))
}

fn settings_of(
    value_field: &str,
    record_columns: &serde_json::Value,
) -> crate::v3::domain::personal::PersonalSettings {
    serde_json::from_value(json!({
        "person_field": "person",
        "value_field": value_field,
        "unit": null,
        "format": "number",
        "direction": "higher_is_better",
        "description": "Records in the period",
        "record_columns": record_columns
    }))
    .unwrap_or_else(|error| panic!("the settings parse: {error}"))
}

struct PersonalPage {
    relation: Option<RecordRelation>,
    compiled: crate::v3::domain::query::metric_query::CompiledQuery,
    columns: Vec<Column>,
}

impl PersonalPage {
    fn of(links: &RecordLinks, query: &MetricQuery) -> Self {
        Self::of_value(links, query, "records")
    }

    fn of_value(links: &RecordLinks, query: &MetricQuery, value_field: &str) -> Self {
        Self::of_settings(
            links,
            query,
            &settings_of(value_field, &serde_json::Value::Null),
        )
    }

    fn of_settings(
        links: &RecordLinks,
        query: &MetricQuery,
        settings: &crate::v3::domain::personal::PersonalSettings,
    ) -> Self {
        let now = chrono::DateTime::parse_from_rfc3339("2026-09-10T15:00:00Z")
            .unwrap_or_else(|error| panic!("the synthetic clock parses: {error}"))
            .to_utc();
        let window = RequestedRange::parse("2026-09-01/2026-09-08")
            .and_then(|range| range.resolve(now))
            .unwrap_or_else(|error| panic!("the window resolves: {error}"));

        let relation = links.relation_read_by(query);
        let keys = relation
            .map(RecordRelation::record_keys)
            .unwrap_or_default();
        let compiled = query
            .personal_records(
                &PersonalRead {
                    settings,
                    person: crate::v3::domain::access::PersonId::new(uuid::Uuid::from_u128(1)),
                    window: &window,
                    keys: &keys,
                },
                &QueryScope::test(),
                TableEngine::Other,
                None,
            )
            .unwrap_or_else(|error| panic!("compiles: {error}"));
        let columns = columns_of(
            &query.personal_record_kinds(settings, None, &keys),
            &query.personal_record_labels(settings, &keys),
            &compiled,
        );

        Self {
            relation,
            compiled,
            columns,
        }
    }

    fn shown(&self) -> Vec<(&str, ColumnKind)> {
        self.columns
            .iter()
            .map(|column| (column.key.as_str(), column.kind))
            .collect()
    }

    fn titles(&self) -> Vec<Option<&str>> {
        self.columns
            .iter()
            .map(|column| column.label.as_ref().map(FieldLabel::as_str))
            .collect()
    }

    fn row(&self, links: &RecordLinks, read: serde_json::Value) -> (Option<String>, Vec<String>) {
        let serde_json::Value::Object(row) = read else {
            panic!("a row is an object");
        };
        let link = self
            .relation
            .and_then(|relation| links.link(relation, &row));
        let values = presented(row, &self.columns, self.compiled.identity());

        (link, values.keys().cloned().collect())
    }
}

fn read_row(named: &str, reference: &str, carried: &[(&str, &str)]) -> serde_json::Value {
    let mut row = json!({
        "time": "2026-09-02 10:00:00",
        "person": "Alice Example",
        TWIN_COLUMN: "1"
    });
    row[named] = json!(reference);
    for (column, value) in carried {
        row[carried_column(column)] = json!(value);
    }

    row
}

#[test]
fn personal_records_over_a_linked_table_name_each_record_and_link_it() {
    let links = configured_links();
    let cases = [
        (
            "insight.task_issue_state",
            "issue",
            "id_readable",
            vec![
                ("data_source", "youtrack"),
                ("insight_source_id", "tracker-a"),
                ("id_readable", "EX-7"),
            ],
            "https://tracker.example.com/issue/EX-7",
        ),
        (
            "silver.class_git_pull_requests",
            "pull_request",
            "pr_number",
            vec![
                ("data_source", "insight_github"),
                ("insight_source_id", "source-a"),
                ("pr_number", "7"),
                ("project_key", "group"),
                ("repo_slug", "app"),
            ],
            "https://git.example.com/group/app/pull/7",
        ),
    ];

    for (table, named, reference, carried, expected) in cases {
        let page = PersonalPage::of(&links, &counted_by_person(table));

        assert_eq!(
            page.shown(),
            [
                ("time", ColumnKind::Date),
                (named, ColumnKind::Text),
                ("person", ColumnKind::Text)
            ],
            "should name the record after the time: {table}"
        );
        assert!(
            page.compiled
                .sql()
                .contains(&format!("toString(`__f`.`{reference}`) AS `{named}`")),
            "should read the reference as text: {table}: {}",
            page.compiled.sql()
        );

        let hidden: Vec<String> = carried
            .iter()
            .map(|(column, _)| carried_column(column))
            .chain([TWIN_COLUMN.to_owned()])
            .collect();
        assert_eq!(
            page.compiled.identity().columns(),
            hidden,
            "should carry the keys: {table}"
        );
        assert!(
            !page.columns.iter().any(|column| is_reserved(&column.key)),
            "should show no reserved name: {table}"
        );

        let (link, values) = page.row(&links, read_row(named, carried[2].1, &carried));
        assert_eq!(link.as_deref(), Some(expected), "should link: {table}");
        let mut shown = vec![named, "person", "time"];
        shown.sort_unstable();
        assert_eq!(values, shown, "should show no carried key: {table}");
    }
}

#[test]
fn personal_records_page_by_the_carried_keys_of_a_linked_table() {
    let page = PersonalPage::of(
        &configured_links(),
        &counted_by_person("insight.task_issue_state"),
    );
    let order = OrderKey::build(&page.columns, &sort("time", true), page.compiled.identity());

    let (sql, _) = wrap(
        &page.compiled,
        &order,
        &[],
        Some("ex-7"),
        None,
        50,
        &page.columns,
    );

    let reference = carried_column("id_readable");
    assert!(
        sql.contains(&format!(
            "ifNull(toString(__i.`person`), ''), ifNull(toString(__i.`{}`), '')",
            carried_column("data_source")
        )),
        "{sql}"
    );
    assert!(
        sql.contains(&format!("ifNull(toString(__m.`{reference}`), '')")),
        "{sql}"
    );
    assert!(
        sql.contains("positionCaseInsensitiveUTF8(ifNull(toString(__m.`issue`), ''), ?) > 0"),
        "{sql}"
    );
    assert!(
        !sql.contains(&format!("toString(__m.`{reference}`), ''), ?)")),
        "should not search a carried key: {sql}"
    );
}

#[test]
fn personal_records_keep_a_column_the_metric_already_names_like_the_record() {
    let links = configured_links();
    let mut body = json!({
        "table": "insight.task_issue_state",
        "time": { "column": "happened_at", "type": "datetime" },
        "fields": [
            { "column": "person_email", "type": "string", "as_name": "person", "person": "email" },
            { "column": "summary", "type": "string", "as_name": "issue" },
            { "agg": "count", "type": "int", "as_name": "records" }
        ],
        "group_by": ["person"]
    });
    let query: MetricQuery =
        serde_json::from_value(body.take()).unwrap_or_else(|error| panic!("valid metric: {error}"));

    let page = PersonalPage::of(&links, &query);

    assert_eq!(
        page.shown(),
        [
            ("time", ColumnKind::Date),
            ("person", ColumnKind::Text),
            ("issue", ColumnKind::Text)
        ]
    );
    assert!(
        !page
            .compiled
            .sql()
            .contains("toString(`__f`.`id_readable`) AS `issue`"),
        "{}",
        page.compiled.sql()
    );
    assert_eq!(page.relation, Some(RecordRelation::Issue));
    assert!(
        page.compiled
            .identity()
            .columns()
            .contains(&carried_column("id_readable").as_str())
    );

    let counted: MetricQuery = serde_json::from_value(json!({
        "table": "insight.task_issue_state",
        "time": { "column": "happened_at", "type": "datetime" },
        "fields": [
            { "column": "person_email", "type": "string", "as_name": "person", "person": "email" },
            { "agg": "count", "type": "int", "as_name": "issue" }
        ],
        "group_by": ["person"]
    }))
    .unwrap_or_else(|error| panic!("valid metric: {error}"));
    assert_eq!(
        PersonalPage::of_value(&links, &counted, "issue").shown(),
        [("time", ColumnKind::Date), ("person", ColumnKind::Text)],
        "should not name the record like the value field"
    );
}

#[test]
fn personal_records_with_record_columns_show_the_reference_those_columns_and_the_date() {
    let links = configured_links();
    let settings = settings_of(
        "records",
        &json!([
            { "key": "title", "column": "summary", "type": "string", "label": "Title" },
            { "key": "kind", "column": "issue_type", "type": "string", "label": "Type" }
        ]),
    );

    let page = PersonalPage::of_settings(
        &links,
        &counted_by_person("insight.task_issue_state"),
        &settings,
    );

    assert_eq!(
        page.shown(),
        [
            ("ref", ColumnKind::Text),
            ("title", ColumnKind::Text),
            ("kind", ColumnKind::Text),
            ("time", ColumnKind::Date)
        ]
    );
    assert_eq!(
        page.titles(),
        [Some("Ref"), Some("Title"), Some("Type"), Some("Date")]
    );
    let days: Vec<bool> = page.columns.iter().map(|column| column.day).collect();
    assert_eq!(days, [false, false, false, true]);
    assert_eq!(
        records::newest_first(None, &page.columns),
        sort("time", true)
    );

    let carried = [
        ("data_source", "youtrack"),
        ("insight_source_id", "tracker-a"),
        ("id_readable", "EX-7"),
    ];
    let mut read = read_row("ref", "EX-7", &carried);
    read["title"] = json!("Fix the login page");
    read["kind"] = json!("Bug");
    let (link, _) = page.row(&links, read);
    assert_eq!(
        link.as_deref(),
        Some("https://tracker.example.com/issue/EX-7")
    );
    assert!(
        !page.compiled.sql().contains("AS `person`"),
        "should show no field of the metric: {}",
        page.compiled.sql()
    );
}

#[test]
fn personal_records_over_a_source_with_no_relation_read_as_before() {
    let links = configured_links();
    let page = PersonalPage::of(&links, &counted_by_person("events"));

    assert_eq!(page.relation, None);
    assert_eq!(
        page.shown(),
        [("time", ColumnKind::Date), ("person", ColumnKind::Text)]
    );
    assert!(
        page.columns.iter().all(|column| !column.day),
        "should show the full time"
    );
    assert_eq!(page.compiled.identity().columns(), [TWIN_COLUMN]);
    let (link, values) = page.row(
        &links,
        json!({ "time": "2026-09-02 10:00:00", "person": "Alice Example", TWIN_COLUMN: "1" }),
    );
    assert_eq!(link, None);
    assert_eq!(values, ["person", "time"]);

    let over_a_dataset: MetricQuery = serde_json::from_value(json!({
        "dataset": "task_issue_state",
        "time": { "field": "occurred_at" },
        "fields": [
            { "field": "author", "type": "string", "as_name": "author" },
            { "type": "int", "agg": "count", "as_name": "records" }
        ],
        "group_by": ["author"]
    }))
    .unwrap_or_else(|error| panic!("valid metric: {error}"));
    assert_eq!(links.relation_read_by(&over_a_dataset), None);

    let unconfigured = RecordLinks::default();
    assert_eq!(
        unconfigured.relation_read_by(&counted_by_person("insight.task_issue_state")),
        None
    );
}
