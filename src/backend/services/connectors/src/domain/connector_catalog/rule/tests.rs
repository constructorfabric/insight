use serde::Deserialize;
use serde_json::{Value, json};

use super::{Rule, RuleText};

type R = Result<(), Box<dyn std::error::Error>>;

#[derive(Debug, Deserialize)]
struct SharedRule {
    #[serde(flatten)]
    text: RuleText,
    cases: Vec<Example>,
}

#[derive(Debug, Deserialize)]
struct Example {
    case: String,
    config: Value,
    met: bool,
}

fn rule(schema: Value) -> RuleText {
    RuleText {
        field: "example_groups".to_owned(),
        message: "Enter at least one group.".to_owned(),
        schema,
    }
}

#[test]
fn a_config_meets_a_rule_only_when_the_cdk_accepts_it() -> R {
    let shared: Vec<SharedRule> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../ingestion/tests/connectors/meta/testdata/form-rules.json"
    )))?;

    for SharedRule { text, cases } in shared {
        let rule = Rule::compile(text)?;
        assert!(!cases.is_empty(), "{} has no case", rule.field);
        for Example { case, config, met } in cases {
            assert_eq!(rule.is_met_by(&config), met, "{case}");
        }
    }
    Ok(())
}

#[test]
fn a_rule_that_needs_another_document_or_an_unbounded_match_does_not_compile() -> R {
    let file = std::env::temp_dir().join(format!("example-rule-{}.json", uuid::Uuid::new_v4()));
    std::fs::write(&file, "{}")?;
    let from_file = Rule::compile(rule(json!({"$ref": format!("file://{}", file.display())})));
    std::fs::remove_file(&file)?;
    assert!(from_file.is_err(), "file reference");

    for (case, schema) in [
        (
            "remote reference",
            json!({"$ref": "https://schemas.example.com/rule.json"}),
        ),
        (
            "look-ahead",
            json!({"properties": {"example_url": {"pattern": "(?!x)y"}}}),
        ),
        ("unknown type", json!({"type": "example"})),
    ] {
        assert!(Rule::compile(rule(schema)).is_err(), "{case}");
    }
    Ok(())
}
