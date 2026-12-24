use serde_json::json;

use super::*;

fn query(value: serde_json::Value) -> MetricQuery {
    serde_json::from_value(value).unwrap_or_else(|error| panic!("valid metric: {error}"))
}

fn reviews() -> Declaration {
    serde_json::from_value(json!({
        "title": "Reviews",
        "fields": [
            { "name": "reviewer", "path": "reviewer", "type": "string", "person": "email" },
            { "name": "repository", "path": "repository", "type": "string" },
            { "name": "comments", "path": "comments", "type": "int" },
            { "name": "reviewed_at", "path": "reviewed_at", "type": "datetime" }
        ]
    }))
    .unwrap_or_else(|error| panic!("valid declaration: {error}"))
}

fn settings(person: &str, value: &str) -> PersonalSettings {
    PersonalSettings {
        person_field: person.to_owned(),
        value_field: value.to_owned(),
        unit: None,
        format: MetricFormat::Number,
        direction: Direction::HigherIsBetter,
        description: "Reviews left in the period".to_owned(),
        record_columns: None,
    }
}

fn per_reviewer(value: &serde_json::Value) -> MetricQuery {
    query(json!({
        "dataset": "reviews",
        "fields": [
            { "field": "reviewer", "type": "string", "as_name": "reviewer" },
            { "field": "repository", "type": "string", "as_name": "repository" },
            value
        ],
        "group_by": ["reviewer", "repository"]
    }))
}

fn summed() -> serde_json::Value {
    json!({ "field": "comments", "type": "int", "agg": "sum", "as_name": "comments" })
}

#[test]
fn settings_need_a_person_field() {
    let metric = per_reviewer(&summed());
    let declaration = reviews();

    assert_eq!(
        settings("author", "comments").check(&metric, Some(&declaration)),
        Err(SettingsError::NoPersonField("author".to_owned()))
    );
    assert_eq!(
        settings("repository", "comments").check(&metric, Some(&declaration)),
        Err(SettingsError::NoPersonHandle("repository".to_owned()))
    );
}

#[test]
fn a_person_handle_may_come_from_the_dataset_declaration() {
    let metric = per_reviewer(&summed());

    assert_eq!(
        settings("reviewer", "comments").check(&metric, Some(&reviews())),
        Ok(Calculation::Sum)
    );
    assert_eq!(
        settings("reviewer", "comments").check(&metric, None),
        Err(SettingsError::NoPersonHandle("reviewer".to_owned())),
        "a dataset metric gets its handle from the declaration only"
    );
}

#[test]
fn a_person_handle_may_come_from_person_on_a_table_field() {
    let metric = query(json!({
        "table": "reviews",
        "fields": [
            { "column": "reviewer_email", "type": "string", "person": "email", "as_name": "reviewer" },
            { "column": "repository", "type": "string", "as_name": "repository" },
            { "type": "int", "agg": "count", "as_name": "reviews" }
        ],
        "group_by": ["reviewer", "repository"]
    }));

    assert_eq!(
        settings("reviewer", "reviews").check(&metric, None),
        Ok(Calculation::Count)
    );
    assert_eq!(
        settings("repository", "reviews").check(&metric, None),
        Err(SettingsError::NoPersonHandle("repository".to_owned()))
    );
}

#[test]
fn an_aggregated_person_field_names_no_one_person() {
    let metric = query(json!({
        "dataset": "reviews",
        "fields": [
            { "field": "repository", "type": "string", "as_name": "repository" },
            { "field": "reviewer", "type": "string", "agg": "count", "as_name": "reviewers" },
            summed()
        ],
        "group_by": ["repository"]
    }));

    assert_eq!(
        settings("reviewers", "comments").check(&metric, Some(&reviews())),
        Err(SettingsError::AggregatedPerson("reviewers".to_owned()))
    );
}

#[test]
fn settings_need_an_aggregated_number() {
    let declaration = reviews();
    let plain = per_reviewer(&json!({ "field": "comments", "type": "int", "as_name": "comments" }));
    let latest = per_reviewer(
        &json!({ "field": "repository", "type": "string", "agg": "max", "as_name": "latest" }),
    );
    let latest_day = per_reviewer(
        &json!({ "field": "reviewed_at", "type": "string", "agg": "max", "as_name": "latest" }),
    );

    assert_eq!(
        settings("reviewer", "comments").check(&plain, Some(&declaration)),
        Err(SettingsError::NotAggregated("comments".to_owned()))
    );
    assert_eq!(
        settings("reviewer", "latest").check(&latest, Some(&declaration)),
        Err(SettingsError::NotANumber("latest".to_owned()))
    );
    assert_eq!(
        settings("reviewer", "latest").check(&latest_day, Some(&declaration)),
        Err(SettingsError::NotANumber("latest".to_owned()))
    );
    assert_eq!(
        settings("reviewer", "absent").check(&plain, Some(&declaration)),
        Err(SettingsError::NoValueField("absent".to_owned()))
    );
}

#[test]
fn a_personal_value_cannot_read_the_last_value() {
    let declaration = reviews();
    let last = per_reviewer(
        &json!({ "field": "comments", "type": "int", "agg": "last", "as_name": "latest" }),
    );

    assert_eq!(
        settings("reviewer", "latest").check(&last, Some(&declaration)),
        Err(SettingsError::LastValue("latest".to_owned()))
    );
}

#[test]
fn a_ratio_field_is_calculation_ratio() {
    let ratio = |percent: bool| {
        query(json!({
            "dataset": "reviews",
            "fields": [
                { "field": "reviewer", "type": "string", "as_name": "reviewer" },
                summed(),
                { "type": "int", "agg": "count", "as_name": "reviews" },
                {
                    "type": "float",
                    "divide": ["comments", "reviews"],
                    "percent": percent,
                    "as_name": "per_review"
                }
            ],
            "group_by": ["reviewer"]
        }))
    };
    let declaration = reviews();

    assert_eq!(
        settings("reviewer", "per_review").check(&ratio(false), Some(&declaration)),
        Ok(Calculation::Ratio)
    );
    assert_eq!(
        settings("reviewer", "per_review").check(&ratio(true), Some(&declaration)),
        Ok(Calculation::Percent)
    );
}

#[test]
fn a_ratio_needs_aggregated_sides() {
    let metric = query(json!({
        "dataset": "reviews",
        "fields": [
            { "field": "reviewer", "type": "string", "as_name": "reviewer" },
            { "field": "comments", "type": "int", "as_name": "comments" },
            { "type": "int", "agg": "count", "as_name": "reviews" },
            { "type": "float", "divide": ["comments", "reviews"], "as_name": "per_review" }
        ],
        "group_by": ["reviewer", "comments"]
    }));

    assert_eq!(
        settings("reviewer", "per_review").check(&metric, Some(&reviews())),
        Err(SettingsError::UnaggregatedRatio("per_review".to_owned()))
    );
}

#[test]
fn each_aggregate_is_its_own_calculation() {
    let declaration = reviews();

    for (agg, calculation) in [
        ("count", Calculation::Count),
        ("count_distinct", Calculation::CountDistinct),
        ("sum", Calculation::Sum),
        ("avg", Calculation::Avg),
        ("min", Calculation::Min),
        ("max", Calculation::Max),
    ] {
        let metric = per_reviewer(
            &json!({ "field": "comments", "type": "int", "agg": agg, "as_name": "comments" }),
        );

        assert_eq!(
            settings("reviewer", "comments").check(&metric, Some(&declaration)),
            Ok(calculation),
            "{agg}"
        );
    }
}

#[test]
fn a_percentile_is_its_own_calculation() {
    let metric = per_reviewer(&json!({
        "field": "comments", "type": "int", "agg": "percentile", "p": 0.5, "as_name": "comments"
    }));

    assert_eq!(
        settings("reviewer", "comments").check(&metric, Some(&reviews())),
        Ok(Calculation::Percentile)
    );
}

#[test]
fn settings_refuse_a_metric_with_a_name_the_service_keeps_for_itself() {
    let declaration = reviews();

    for kept in ["__rows", "__person_id", "__p0", "__drilldown_key"] {
        let metric = query(json!({
            "dataset": "reviews",
            "fields": [
                { "field": "reviewer", "type": "string", "as_name": "reviewer" },
                { "field": "comments", "type": "int", "agg": "sum", "as_name": kept },
                { "field": "comments", "type": "int", "agg": "sum", "as_name": "comments" }
            ],
            "group_by": ["reviewer"]
        }));

        assert_eq!(
            settings("reviewer", "comments").check(&metric, Some(&declaration)),
            Err(SettingsError::ReservedName(kept.to_owned())),
            "{kept}"
        );
    }
}

#[test]
fn settings_refuse_a_record_column_named_like_the_record_time() {
    let metric = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": "email" },
            { "column": "spent", "type": "int", "agg": "sum", "as_name": "time" }
        ],
        "group_by": ["author"]
    }));

    assert_eq!(
        settings("author", "time").check(&metric, None),
        Err(SettingsError::RecordTime)
    );
}

#[test]
fn a_ratio_may_be_named_like_the_record_time() {
    let metric = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": "email" },
            { "column": "spent", "type": "int", "agg": "sum", "as_name": "spent" },
            { "agg": "count", "type": "int", "as_name": "events" },
            { "divide": ["spent", "events"], "type": "float", "as_name": "time" }
        ],
        "group_by": ["author"]
    }));

    assert_eq!(
        settings("author", "time").check(&metric, None),
        Ok(Calculation::Ratio)
    );
}

#[test]
fn a_personal_metric_needs_a_time_source() {
    let clocked: Declaration = serde_json::from_value(json!({
        "title": "Reviews",
        "fields": [
            { "name": "reviewer", "path": "reviewer", "type": "string", "person": "email" },
            { "name": "repository", "path": "repository", "type": "string" },
            { "name": "comments", "path": "comments", "type": "int" },
            { "name": "reviewed_at", "path": "reviewed_at", "type": "datetime",
              "default_clock": true }
        ]
    }))
    .unwrap_or_else(|error| panic!("valid declaration: {error}"));
    let clockless = per_reviewer(&summed());
    let own_clock = query(json!({
        "dataset": "reviews",
        "time": { "field": "reviewed_at" },
        "fields": [
            { "field": "reviewer", "type": "string", "as_name": "reviewer" },
            summed()
        ],
        "group_by": ["reviewer"]
    }));
    let table = query(json!({
        "table": "reviews",
        "fields": [
            { "column": "reviewer_email", "type": "string", "person": "email", "as_name": "reviewer" },
            { "type": "int", "agg": "count", "as_name": "reviews" }
        ],
        "group_by": ["reviewer"]
    }));

    assert_eq!(
        settings("reviewer", "comments").check_timed(&clockless, Some(&reviews())),
        Err(SettingsError::Clockless)
    );
    assert_eq!(
        settings("reviewer", "comments").check_timed(&clockless, Some(&clocked)),
        Ok(Calculation::Sum)
    );
    assert_eq!(
        settings("reviewer", "comments").check_timed(&own_clock, Some(&reviews())),
        Ok(Calculation::Sum)
    );
    assert_eq!(
        settings("reviewer", "reviews").check_timed(&table, None),
        Err(SettingsError::Clockless)
    );
    assert_eq!(
        settings("author", "comments").check_timed(&clockless, Some(&reviews())),
        Err(SettingsError::NoPersonField("author".to_owned())),
        "settings that do not fit say so before the clock"
    );
}

#[test]
fn settings_read_format_and_direction_in_snake_case() {
    let read: PersonalSettings = serde_json::from_value(json!({
        "person_field": "reviewer",
        "value_field": "hours",
        "unit": "h",
        "format": "duration",
        "direction": "lower_is_better",
        "description": "Hours to the first review"
    }))
    .unwrap_or_else(|error| panic!("full settings read: {error}"));

    assert_eq!(
        read,
        PersonalSettings {
            person_field: "reviewer".to_owned(),
            value_field: "hours".to_owned(),
            unit: Some("h".to_owned()),
            format: MetricFormat::Duration,
            direction: Direction::LowerIsBetter,
            description: "Hours to the first review".to_owned(),
            record_columns: None,
        }
    );
    assert_eq!(
        serde_json::to_value(Calculation::Percent).ok(),
        Some(json!("percent"))
    );
}

fn read_record_columns(
    person: &str,
    value: &str,
    columns: serde_json::Value,
) -> Result<PersonalSettings, serde_json::Error> {
    let mut written = serde_json::to_value(settings(person, value))
        .unwrap_or_else(|error| panic!("settings write: {error}"));
    written["record_columns"] = columns;

    serde_json::from_value(written)
}

fn with_record_columns(person: &str, value: &str, columns: serde_json::Value) -> PersonalSettings {
    read_record_columns(person, value, columns)
        .unwrap_or_else(|error| panic!("settings read: {error}"))
}

fn reviewed_issues() -> MetricQuery {
    query(json!({
        "table": "issues",
        "time": { "column": "resolved_at" },
        "fields": [
            { "column": "assignee_email", "type": "string", "person": "email", "as_name": "assignee" },
            { "type": "int", "agg": "count", "as_name": "resolved" }
        ],
        "group_by": ["assignee"]
    }))
}

#[test]
fn settings_with_no_record_columns_write_the_same_json_as_before() {
    let written = serde_json::to_value(settings("reviewer", "comments"))
        .unwrap_or_else(|error| panic!("settings write: {error}"));

    assert_eq!(
        written,
        json!({
            "person_field": "reviewer",
            "value_field": "comments",
            "unit": null,
            "format": "number",
            "direction": "higher_is_better",
            "description": "Reviews left in the period"
        })
    );

    let read: PersonalSettings =
        serde_json::from_value(written).unwrap_or_else(|error| panic!("settings read: {error}"));
    assert_eq!(read.record_columns, None, "{read:?}");
}

#[test]
fn settings_keep_an_empty_record_columns_list() {
    let read = with_record_columns("assignee", "resolved", json!([]));

    assert_eq!(read.record_columns, Some(Vec::new()), "{read:?}");
    assert_eq!(read.listed_columns(), Some([].as_slice()));

    let written =
        serde_json::to_value(&read).unwrap_or_else(|error| panic!("settings write: {error}"));
    assert_eq!(written["record_columns"], json!([]));
}

#[test]
fn settings_read_record_columns_in_their_order() {
    let read = with_record_columns(
        "assignee",
        "resolved",
        json!([
            { "key": "title", "column": "summary", "type": "string", "label": "Title" },
            { "key": "kind", "column": "issue_type", "type": "string", "label": "Type" }
        ]),
    );

    let listed = read.listed_columns().unwrap_or_default();
    let keys: Vec<&str> = listed.iter().map(|column| column.key.as_str()).collect();
    assert_eq!(keys, ["title", "kind"]);
    assert_eq!(listed[0].source, RecordSource::Column("summary".to_owned()));
    assert_eq!(listed[1].label.as_str(), "Type");

    let written =
        serde_json::to_value(&read).unwrap_or_else(|error| panic!("settings write: {error}"));
    assert_eq!(
        written["record_columns"][0],
        json!({ "key": "title", "column": "summary", "type": "string", "label": "Title" })
    );
}

#[test]
fn record_columns_of_a_table_metric_read_columns_of_its_table() {
    let metric = reviewed_issues();
    let read = |entry: serde_json::Value| {
        with_record_columns("assignee", "resolved", json!([entry])).check(&metric, None)
    };

    assert_eq!(
        read(json!({ "key": "title", "column": "summary", "type": "string", "label": "Title" })),
        Ok(Calculation::Count)
    );
    assert_eq!(
        read(json!({ "key": "title", "field": "summary", "type": "string", "label": "Title" })),
        Err(SettingsError::RecordColumnSource(0))
    );
}

#[test]
fn a_record_column_names_one_column_or_one_field() {
    let read = |entry: serde_json::Value| {
        read_record_columns("assignee", "resolved", json!([entry]))
            .map(|read| read.record_columns)
            .map_err(|error| error.to_string())
    };

    assert_eq!(
        read(json!({ "key": "repo", "field": "repository", "type": "string", "label": "Repo" }))
            .ok()
            .flatten()
            .map(|listed| listed[0].source.clone()),
        Some(RecordSource::Field("repository".to_owned()))
    );
    let refusal = |entry: serde_json::Value| match read(entry.clone()) {
        Ok(read) => panic!("should refuse {entry}: {read:?}"),
        Err(refusal) => refusal,
    };
    let neither = refusal(json!({ "key": "title", "type": "string", "label": "Title" }));
    assert!(
        neither.contains(
            "record column `title` names no `column` and no `field`: give one `column` \
             of the metric's table or one `field` of its dataset"
        ),
        "{neither}"
    );
    let both = refusal(
        json!({ "key": "title", "column": "summary", "field": "summary",
                               "type": "string", "label": "Title" }),
    );
    assert!(
        both.contains(
            "record column `title` names a `column` and a `field`: give only the `column` \
             of the metric's table or only the `field` of its dataset"
        ),
        "{both}"
    );
    let unknown = refusal(
        json!({ "key": "title", "column": "summary", "colour": "red",
                                  "type": "string", "label": "Title" }),
    );
    assert!(unknown.contains("colour"), "{unknown}");
}

#[test]
fn record_columns_of_a_dataset_metric_read_fields_its_declaration_holds() {
    let metric = per_reviewer(&summed());
    let declaration = reviews();
    let read = |entry: serde_json::Value| {
        with_record_columns("reviewer", "comments", json!([entry]))
            .check(&metric, Some(&declaration))
    };

    assert_eq!(
        read(json!({ "key": "repo", "field": "repository", "type": "string", "label": "Repo" })),
        Ok(Calculation::Sum)
    );
    assert_eq!(
        read(json!({ "key": "repo", "column": "repository", "type": "string", "label": "Repo" })),
        Err(SettingsError::RecordFieldSource(0))
    );
    assert_eq!(
        read(json!({ "key": "repo", "field": "project", "type": "string", "label": "Repo" })),
        Err(SettingsError::UnknownRecordField("project".to_owned()))
    );
}

#[test]
fn record_columns_refuse_a_key_the_records_cannot_show() {
    let metric = reviewed_issues();
    let read = |columns: serde_json::Value| {
        with_record_columns("assignee", "resolved", columns).check(&metric, None)
    };
    let entry =
        |key: &str| json!({ "key": key, "column": "summary", "type": "string", "label": "Title" });

    assert_eq!(
        read(json!([entry("__drilldown_key")])),
        Err(SettingsError::ReservedRecordKey(
            "__drilldown_key".to_owned()
        ))
    );
    assert_eq!(
        read(json!([entry("time")])),
        Err(SettingsError::RecordTimeKey)
    );
    assert_eq!(
        read(json!([entry("ref")])),
        Err(SettingsError::RecordRefKey)
    );
    assert_eq!(
        read(json!([entry("title"), entry("title")])),
        Err(SettingsError::RepeatedRecordKey("title".to_owned()))
    );
    for odd in ["", "two words", "title`"] {
        assert_eq!(
            read(json!([entry(odd)])),
            Err(SettingsError::RecordName(odd.to_owned())),
            "should refuse: {odd:?}"
        );
    }
    assert_eq!(
        read(json!([{ "key": "title", "column": "summary`", "type": "string", "label": "Title" }])),
        Err(SettingsError::RecordName("summary`".to_owned()))
    );
}

#[test]
fn a_record_column_needs_a_label_on_one_line() {
    let labelled = |label: serde_json::Value| {
        let mut written = serde_json::to_value(settings("assignee", "resolved"))
            .unwrap_or_else(|error| panic!("settings write: {error}"));
        written["record_columns"] =
            json!([{ "key": "title", "column": "summary", "type": "string", "label": label }]);

        serde_json::from_value::<PersonalSettings>(written)
    };

    assert!(labelled(json!("Title")).is_ok());
    for label in [json!(""), json!("Two\nlines"), json!(null)] {
        let read = labelled(label.clone());

        assert!(read.is_err(), "should refuse label {label}: {read:?}");
    }
}

#[test]
fn settings_refuse_a_key_they_do_not_know() {
    let read = serde_json::from_value::<PersonalSettings>(json!({
        "person_field": "reviewer",
        "value_field": "comments",
        "format": "number",
        "direction": "neutral",
        "description": "Comments",
        "colour": "green"
    }));

    assert!(read.is_err(), "{read:?}");
}
