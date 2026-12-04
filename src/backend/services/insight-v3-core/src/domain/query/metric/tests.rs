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
