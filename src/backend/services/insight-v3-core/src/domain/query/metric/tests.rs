use serde_json::{Value, json};

use super::*;

fn plain(field: &Value) -> Value {
    json!({
        "table": "silver.class_ai_assistant_usage",
        "fields": [
            { "column": "tool", "type": "string", "as_name": "tool" },
            field
        ],
        "group_by": ["tool"]
    })
}

fn combined(field: &Value) -> Value {
    json!({
        "combine": { "chat": "chat-sessions", "code": "code-sessions" },
        "group_by": ["tool"],
        "fields": [{ "as_name": "chat_sessions", "field": "chat.sessions" }, field]
    })
}

fn labels_of(body: Value) -> BTreeMap<String, String> {
    Metric::parse(body)
        .unwrap_or_else(|error| panic!("the metric parses: {error}"))
        .labels()
        .into_iter()
        .map(|(name, label)| (name, label.into()))
        .collect()
}

#[test]
fn a_field_label_names_its_column_and_an_unlabelled_column_has_none() {
    let cases = [
        plain(&json!({
            "column": "sessions", "type": "int", "agg": "sum", "as_name": "code_sessions",
            "label": "  Code sessions "
        })),
        combined(&json!({
            "as_name": "code_sessions", "field": "code.sessions", "label": "  Code sessions "
        })),
        json!({
            "combine": { "chat": "chat-sessions", "code": "code-sessions" },
            "group_by": ["tool"],
            "fields": [
                { "as_name": "chat_sessions", "field": "chat.sessions" },
                { "as_name": "code_cli", "field": "code.cli" },
                { "as_name": "code_ide", "field": "code.ide" },
                { "as_name": "code_sessions", "add": ["code_cli", "code_ide"], "label": "  Code sessions " }
            ]
        }),
    ];

    for body in cases {
        assert_eq!(
            labels_of(body.clone()),
            BTreeMap::from([("code_sessions".to_owned(), "Code sessions".to_owned())]),
            "should name only the labelled column: {body}"
        );
    }
}

#[test]
fn a_label_of_sixty_four_characters_is_kept() {
    let longest = "a".repeat(64);

    let labels = labels_of(plain(&json!({
        "column": "sessions", "type": "int", "agg": "sum", "as_name": "code_sessions",
        "label": longest
    })));

    assert_eq!(labels.get("code_sessions"), Some(&longest));
}

#[test]
fn a_label_that_is_blank_too_long_on_two_lines_or_not_text_is_refused() {
    let refused = [
        json!(""),
        json!("   "),
        json!("a".repeat(65)),
        json!("Code\nsessions"),
        json!(42),
    ];

    for label in refused {
        let bodies = [
            plain(&json!({
                "column": "sessions", "type": "int", "agg": "sum", "as_name": "code_sessions",
                "label": label
            })),
            combined(
                &json!({ "as_name": "code_sessions", "field": "code.sessions", "label": label }),
            ),
        ];
        for body in bodies {
            let refusal = Metric::parse(body.clone());
            assert!(refusal.is_err(), "should refuse the label {label}: {body}");
        }
    }
}

#[test]
fn a_refused_label_says_what_a_label_is() {
    let refusal = Metric::parse(plain(&json!({
        "column": "sessions", "type": "int", "agg": "sum", "as_name": "code_sessions", "label": ""
    })));

    let said = refusal.map(|_| ()).err().map(|error| error.to_string());
    assert_eq!(
        said.as_deref(),
        Some(
            "fields[1] `code_sessions`: a field `label` is 1 to 64 characters of text on one line"
        )
    );
}

#[test]
fn a_money_field_is_a_currency_code_with_cents_or_not_and_nothing_else() {
    let kept = [
        json!({ "currency": "USD" }),
        json!({ "currency": "EUR", "cents": true }),
    ];
    let refused = [
        json!({ "currency": "usd" }),
        json!({ "currency": "US" }),
        json!({ "currency": "USDT" }),
        json!({ "cents": true }),
        json!({ "currency": "USD", "scale": 100 }),
        json!("USD"),
    ];

    for money in kept {
        let bodies = [
            plain(&json!({
                "column": "cost", "type": "float", "agg": "sum", "as_name": "spend", "money": money
            })),
            combined(&json!({ "as_name": "spend", "field": "code.spend", "money": money })),
        ];
        for body in bodies {
            assert!(Metric::parse(body.clone()).is_ok(), "should keep: {body}");
        }
    }
    for money in refused {
        let bodies = [
            plain(&json!({
                "column": "cost", "type": "float", "agg": "sum", "as_name": "spend", "money": money
            })),
            combined(&json!({ "as_name": "spend", "field": "code.spend", "money": money })),
        ];
        for body in bodies {
            assert!(
                Metric::parse(body.clone()).is_err(),
                "should refuse: {body}"
            );
        }
    }
}

fn ordered_by(field: &str) -> Value {
    json!({
        "table": "silver.class_pr_activity",
        "time": { "column": "merged_at" },
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "agg": "count", "type": "int", "as_name": "merged" },
            { "agg": "sum", "column": "passed", "type": "int", "as_name": "passed" },
            { "divide": ["passed", "merged"], "type": "float", "as_name": "rate" }
        ],
        "group_by": ["repo"],
        "order_by": { "field": field, "direction": "desc" }
    })
}

#[test]
fn a_metric_orders_by_a_measure_only_when_its_order_field_aggregates_or_divides() {
    let raw = json!({
        "table": "silver.class_pr_activity",
        "fields": [
            { "column": "title", "type": "string", "as_name": "title" },
            { "column": "merged_at", "type": "string", "as_name": "merged_at" }
        ],
        "order_by": { "field": "merged_at", "direction": "desc" }
    });
    let composite = |field: &str| {
        json!({
            "combine": { "chat": "chat-sessions", "code": "code-sessions" },
            "group_by": ["tool"],
            "fields": [
                { "as_name": "chat_sessions", "field": "chat.sessions" },
                { "as_name": "code_sessions", "field": "code.sessions" }
            ],
            "order_by": { "field": field, "direction": "desc" }
        })
    };
    let cases = [
        (ordered_by("merged"), true),
        (ordered_by("rate"), true),
        (ordered_by("repo"), false),
        (ordered_by("bucket"), false),
        (raw, false),
        (composite("code_sessions"), true),
        (composite("tool"), false),
        (composite("bucket"), false),
    ];

    for (body, measure) in cases {
        let metric =
            Metric::parse(body.clone()).unwrap_or_else(|error| panic!("{body} parses: {error}"));
        assert_eq!(
            metric.orders_by_measure(),
            measure,
            "should say whether a measure orders: {body}"
        );
    }
}
