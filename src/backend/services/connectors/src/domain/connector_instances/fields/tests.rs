use serde_json::{Map, Value, json};

use super::{Fields, StoredData, whole_value};
use crate::domain::connector_catalog::{CatalogEntry, Rule, RuleText, load};
use crate::domain::connector_schedules::validation::Violation;

type R = Result<(), Box<dyn std::error::Error>>;

const TOKEN: &str = "example-secret-token";

fn field(key: &str, kind: &str, required: bool, extra: Value) -> Value {
    let mut field = json!({
        "key": key, "title": null, "description": null, "type": kind, "items": null,
        "required": required, "secret": false, "default": null, "order": null,
        "format": null, "pattern": null, "network": null, "credential_route": false
    });
    if let (Some(field), Value::Object(extra)) = (field.as_object_mut(), extra) {
        field.extend(extra);
    }
    field
}

fn entry() -> Result<CatalogEntry, serde_json::Error> {
    serde_json::from_value(json!({
        "name": "example", "title": "Example", "area": "task-tracking", "readme": null,
        "schedule": [], "ui_supported": true, "bundled_connectors": [],
        "fields": [
            field("example_token", "string", true, json!({"secret": true})),
            field("example_spare_token", "string", false, json!({"secret": true})),
            field("example_url", "string", true, json!({"network": "url"})),
            field("example_organizations", "array", true,
                  json!({"items": "string", "min_items": 1, "max_items": 3})),
            field("example_project_ids", "array", false, json!({"items": "integer"})),
            field("example_board_ids", "array", false,
                  json!({"items": "integer", "max_items": 5_000})),
            field("example_page_size", "integer", false, json!({"minimum": 1, "maximum": 300})),
            field("example_use_tls", "boolean", false, json!({})),
            field("example_start_date", "string", false, json!({"format": "date"})),
            field("example_domain", "string", false,
                  json!({"pattern": "^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$"})),
            field("example_label", "string", false, json!({"min_length": 2, "max_length": 5})),
            field("example_filter", "string", false, json!({})),
            field("example_code", "string", false, json!({"pattern": "[0-9]{3}|x"})),
            field("example_mirrors", "array", false,
                  json!({"items": "string", "network": "url"})),
            field("example_exclude", "string", false, json!({"format": "regex"})),
            field("example_excludes", "array", false,
                  json!({"items": "string", "format": "regex"})),
            field("example_codes", "array", false,
                  json!({"items": "string", "pattern": "[0-9]{3}|x"})),
            field("example_days", "array", false,
                  json!({"items": "string", "format": "date"})),
            field("example_names", "array", false,
                  json!({"items": "string", "multiline": true, "max_items": 5_000})),
        ]
    }))
}

fn form(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn complete() -> Map<String, Value> {
    form(json!({
        "example_token": TOKEN,
        "example_url": "https://tracker.example.com",
        "example_organizations": ["example-org"],
        "example_project_ids": [7, 12],
        "example_page_size": 100,
        "example_use_tls": true,
        "example_start_date": "2026-01-15",
        "example_domain": "example-domain",
    }))
}

fn problem_of(key: &str, value: Value) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let mut raw = complete();
    raw.insert(key.to_owned(), value);
    let violations = Fields::validate(&entry()?, &raw).err().unwrap_or_default();
    Ok(violations
        .into_iter()
        .find(|violation| violation.field == key)
        .map(|violation| violation.problem))
}

fn problems(raw: &Map<String, Value>) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let entry = entry()?;
    match Fields::validate(&entry, raw) {
        Ok(_) => Ok(Vec::new()),
        Err(violations) => Ok(violations.into_iter().map(|v| v.field).collect()),
    }
}

#[test]
fn a_valid_form_is_stored_in_the_string_encoding_reconcile_reads() -> R {
    let entry = entry()?;

    let data = Fields::validate(&entry, &complete())
        .map_err(|v| format!("{v:?}"))?
        .encode();

    let expected = [
        ("example_domain", "example-domain"),
        ("example_organizations", r#"["example-org"]"#),
        ("example_page_size", "100"),
        ("example_project_ids", "[7,12]"),
        ("example_start_date", "2026-01-15"),
        ("example_token", TOKEN),
        ("example_url", "https://tracker.example.com"),
        ("example_use_tls", "true"),
    ];
    let actual: Vec<(&str, &str)> = data
        .entries()
        .iter()
        .map(|(key, value)| (key.as_str(), std::str::from_utf8(value).unwrap_or_default()))
        .collect();
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn only_the_fields_of_the_catalog_entry_are_accepted() -> R {
    let mut raw = complete();
    raw.insert(
        "insight_tenant_id".to_owned(),
        json!("0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f"),
    );
    raw.insert("example_unknown".to_owned(), json!("x"));

    assert_eq!(problems(&raw)?, ["example_unknown", "insight_tenant_id"]);
    Ok(())
}

#[test]
fn a_required_field_must_be_present_and_not_empty() -> R {
    let mut raw = complete();
    raw.remove("example_token");
    raw.insert("example_url".to_owned(), json!(""));
    raw.insert("example_organizations".to_owned(), json!([]));
    let mut blank = complete();
    blank.insert("example_token".to_owned(), json!(" \t\n "));

    assert_eq!(
        problems(&raw)?,
        ["example_organizations", "example_token", "example_url"]
    );
    assert_eq!(problems(&blank)?, ["example_token"]);
    Ok(())
}

#[test]
fn each_field_must_have_its_declared_type() -> R {
    let raw = form(json!({
        "example_token": 5,
        "example_url": "https://tracker.example.com",
        "example_organizations": ["example-org", 1],
        "example_project_ids": ["7"],
        "example_page_size": "100",
        "example_use_tls": "yes",
        "example_start_date": 20_260_115,
    }));

    assert_eq!(
        problems(&raw)?,
        [
            "example_organizations",
            "example_page_size",
            "example_project_ids",
            "example_start_date",
            "example_token",
            "example_use_tls",
        ]
    );
    Ok(())
}

#[test]
fn a_pattern_a_date_format_and_a_network_address_are_checked() -> R {
    for (key, value) in [
        ("example_domain", json!("-example")),
        ("example_start_date", json!("2026-13-01")),
        ("example_start_date", json!("15.01.2026")),
        ("example_start_date", json!("2026-1-5")),
        ("example_url", json!("http://tracker.example.com")),
        ("example_url", json!("https://user@tracker.example.com")),
        (
            "example_mirrors",
            json!(["https://mirror.example.com", "http://mirror.example.com"]),
        ),
    ] {
        let mut raw = complete();
        raw.insert(key.to_owned(), value.clone());

        assert_eq!(problems(&raw)?, [key], "{key}={value}");
    }
    Ok(())
}

#[test]
fn an_empty_optional_field_is_left_out_of_the_secret() -> R {
    let entry = entry()?;
    let mut raw = complete();
    raw.insert("example_domain".to_owned(), json!(""));
    raw.insert("example_project_ids".to_owned(), json!([]));
    raw.insert("example_page_size".to_owned(), Value::Null);

    let data = Fields::validate(&entry, &raw)
        .map_err(|v| format!("{v:?}"))?
        .encode();

    for key in ["example_domain", "example_project_ids", "example_page_size"] {
        assert!(!data.entries().contains_key(key), "{key} is stored");
    }
    Ok(())
}

#[test]
fn a_problem_never_repeats_the_value_it_refuses() -> R {
    let entry = entry()?;
    let mut raw = complete();
    raw.insert(
        "example_url".to_owned(),
        json!(format!("https://{TOKEN}@10.0.0.5")),
    );
    raw.insert("example_domain".to_owned(), json!(format!("-{TOKEN}")));
    raw.insert("example_token".to_owned(), json!([TOKEN]));

    let violations = Fields::validate(&entry, &raw)
        .err()
        .ok_or("the form must be refused")?;

    assert_eq!(violations.len(), 3);
    for violation in violations {
        assert!(!violation.problem.contains(TOKEN), "{}", violation.problem);
    }
    Ok(())
}

#[test]
fn a_stored_secret_shows_its_plain_fields_and_only_whether_each_secret_is_set() -> R {
    let entry = entry()?;
    let written = Fields::validate(&entry, &complete())
        .map_err(|v| format!("{v:?}"))?
        .encode();
    let stored = StoredData::new(written.entries().clone());

    let plain = stored.plain_fields(&entry);
    let secrets = stored.secret_fields(&entry);

    assert_eq!(
        Value::Object(plain.into_iter().collect()),
        json!({
            "example_domain": "example-domain",
            "example_organizations": ["example-org"],
            "example_page_size": 100,
            "example_project_ids": [7, 12],
            "example_start_date": "2026-01-15",
            "example_url": "https://tracker.example.com",
            "example_use_tls": true,
        })
    );
    assert_eq!(
        secrets.into_iter().collect::<Vec<_>>(),
        [
            ("example_spare_token".to_owned(), false),
            ("example_token".to_owned(), true)
        ]
    );
    Ok(())
}

#[test]
fn a_merge_patch_keeps_absent_fields_replaces_given_ones_and_clears_nulls() -> R {
    let entry = entry()?;
    let written = Fields::validate(&entry, &complete())
        .map_err(|v| format!("{v:?}"))?
        .encode();
    let stored = StoredData::new(written.entries().clone());

    let merged = stored.apply_merge_patch(
        &entry,
        &form(json!({"example_token": "example-new-token", "example_page_size": null})),
    );
    let data = Fields::validate(&entry, &merged)
        .map_err(|v| format!("{v:?}"))?
        .encode();

    assert_eq!(data.entries()["example_token"], b"example-new-token");
    assert_eq!(
        data.entries()["example_url"],
        b"https://tracker.example.com"
    );
    assert_eq!(data.entries()["example_project_ids"], b"[7,12]");
    assert!(!data.entries().contains_key("example_page_size"));
    Ok(())
}

#[test]
fn a_patch_keeps_the_stored_bytes_of_each_field_it_does_not_name() -> R {
    let entry = entry()?;
    let mut written = Fields::validate(&entry, &complete())
        .map_err(|v| format!("{v:?}"))?
        .encode()
        .entries()
        .clone();
    written.insert("example_organizations".into(), br#"["a", "b"]"#.to_vec());
    let stored = StoredData::new(written);
    let patched = |patch: Value| -> Result<_, Box<dyn std::error::Error>> {
        let patch = form(patch);
        let fields = stored
            .validate_patch(&entry, &patch)
            .map_err(|v| format!("{v:?}"))?;
        Ok(fields.encode_over(&stored, &patch).entries().clone())
    };

    let untouched = patched(json!({}))?;
    let named = patched(json!({"example_organizations": ["a", "b"]}))?;
    let cleared = patched(json!({"example_page_size": null}))?;

    assert_eq!(untouched["example_organizations"], br#"["a", "b"]"#);
    assert_eq!(named["example_organizations"], br#"["a","b"]"#);
    assert!(!cleared.contains_key("example_page_size"));
    Ok(())
}

#[test]
fn a_merge_patch_cannot_clear_a_required_secret_or_name_an_unknown_key() -> R {
    let entry = entry()?;
    let written = Fields::validate(&entry, &complete())
        .map_err(|v| format!("{v:?}"))?
        .encode();
    let stored = StoredData::new(written.entries().clone());

    let merged = stored.apply_merge_patch(&entry, &form(json!({"example_token": null})));
    let unknown = stored.apply_merge_patch(&entry, &form(json!({"example_unknown": null})));

    assert_eq!(problems(&merged)?, ["example_token"]);
    assert_eq!(problems(&unknown)?, ["example_unknown"]);
    Ok(())
}

#[test]
fn a_pattern_must_match_the_whole_value_as_in_the_browser() -> R {
    for (value, accepted) in [
        ("123", true),
        ("x", true),
        ("a123", false),
        ("1234", false),
        ("123\n", false),
        ("xx", false),
    ] {
        let mut raw = complete();
        raw.insert("example_code".to_owned(), json!(value));

        let expected: &[&str] = if accepted { &[] } else { &["example_code"] };
        assert_eq!(problems(&raw)?, expected, "{value:?}");
    }
    Ok(())
}

#[test]
fn a_digit_word_or_space_class_matches_what_the_browser_matches() -> R {
    for (pattern, value, accepted) in [
        (r"\d{4}-\d{2}-\d{2}", "2026-01-15", true),
        (
            r"\d{4}-\d{2}-\d{2}",
            "\u{662}\u{660}\u{662}\u{666}-\u{660}\u{661}-\u{661}\u{665}",
            false,
        ),
        (r"[\d.]+", "2026.01", true),
        (r"[\d.]+", "\u{662}\u{660}", false),
        (r"\D+", "\u{662}\u{660}", true),
        (r"\w+", "example_1", true),
        (r"\w+", "ex\u{e4}mple", false),
        (r"\W", "\u{e4}", true),
        (r"a\sb", "a\u{feff}b", true),
        (r"a\sb", "a\u{85}b", false),
        (r"a\Sb", "a\u{85}b", true),
        (r"\\d", r"\d", true),
    ] {
        let entry: CatalogEntry = serde_json::from_value(json!({
            "name": "example", "title": "Example", "area": "task-tracking", "readme": null,
            "schedule": [], "ui_supported": true, "bundled_connectors": [],
            "fields": [field("example_value", "string", true, json!({"pattern": pattern}))]
        }))?;
        let raw = form(json!({"example_value": value}));

        let matched = Fields::validate(&entry, &raw).is_ok();
        assert_eq!(matched, accepted, "{pattern} against {value:?}");
    }
    Ok(())
}

#[test]
fn every_pattern_of_the_catalog_can_be_checked() -> R {
    let catalog = load(true)?;
    for entry in &catalog.connectors {
        for field in &entry.fields {
            if let Some(pattern) = &field.pattern {
                whole_value(pattern).map_err(|e| format!("{}.{}: {e}", entry.name, field.key))?;
            }
        }
    }
    Ok(())
}

#[test]
fn a_value_must_stay_inside_the_limits_of_its_catalog_field() -> R {
    for (key, value, accepted) in [
        ("example_page_size", json!(1), true),
        ("example_page_size", json!(300), true),
        ("example_page_size", json!(0), false),
        ("example_page_size", json!(301), false),
        ("example_label", json!("ab"), true),
        ("example_label", json!("ééééé"), true),
        ("example_label", json!("a"), false),
        ("example_label", json!("abcdef"), false),
        ("example_organizations", json!(["a", "b", "c"]), true),
        ("example_organizations", json!(["a", "b", "c", "d"]), false),
    ] {
        let mut raw = complete();
        raw.insert(key.to_owned(), value.clone());

        let expected: &[&str] = if accepted { &[] } else { &[key] };
        assert_eq!(problems(&raw)?, expected, "{key}={value}");
    }
    Ok(())
}

#[test]
fn a_text_and_a_list_stay_inside_their_limits() -> R {
    let long_text = "x".repeat(64 * 1024);
    let long_two_byte_text = "é".repeat(32 * 1024);
    let ids = |count: u32| json!((0..count).collect::<Vec<_>>());
    let names = |count: usize| json!(vec!["example_object.example_property"; count]);
    for (case, key, value, accepted) in [
        ("64 KiB", "example_filter", json!(long_text), true),
        (
            "over 64 KiB",
            "example_filter",
            json!(format!("{long_text}x")),
            false,
        ),
        (
            "64 KiB of two-byte text",
            "example_filter",
            json!(long_two_byte_text),
            true,
        ),
        (
            "over 64 KiB of two-byte text",
            "example_filter",
            json!(format!("{long_two_byte_text}é")),
            false,
        ),
        (
            "over 64 KiB in a secret",
            "example_token",
            json!(format!("{long_text}x")),
            false,
        ),
        ("the default count", "example_project_ids", ids(1_000), true),
        (
            "over the default count",
            "example_project_ids",
            ids(1_001),
            false,
        ),
        (
            "the count of the spec",
            "example_board_ids",
            ids(5_000),
            true,
        ),
        (
            "over the count of the spec",
            "example_board_ids",
            ids(5_001),
            false,
        ),
        ("a list over 64 KiB", "example_names", names(5_000), true),
    ] {
        let mut raw = complete();
        raw.insert(key.to_owned(), value);

        let expected: &[&str] = if accepted { &[] } else { &[key] };
        assert_eq!(problems(&raw)?, expected, "{case}");
    }
    Ok(())
}

#[test]
fn a_list_that_one_secret_cannot_hold_is_refused() -> R {
    let mut raw = complete();
    raw.insert(
        "example_names".to_owned(),
        json!(vec!["x".repeat(1024); 1024]),
    );

    assert_eq!(problems(&raw)?, ["fields"]);
    Ok(())
}

#[test]
fn a_list_problem_names_the_item_that_has_it() -> R {
    for (key, value, problem) in [
        (
            "example_names",
            json!(["a", ""]),
            Some("Item 2: Remove this empty item."),
        ),
        (
            "example_names",
            json!([" \t"]),
            Some("Item 1: Remove this empty item."),
        ),
        (
            "example_mirrors",
            json!([""]),
            Some("Item 1: Remove this empty item."),
        ),
        ("example_codes", json!(["123", "x"]), None),
        (
            "example_codes",
            json!(["123", "1234"]),
            Some("Item 2: This value does not have the expected format."),
        ),
        ("example_days", json!(["2026-01-15"]), None),
        (
            "example_days",
            json!(["2026-01-15", "2026-13-01"]),
            Some("Item 2: Enter a date in the form YYYY-MM-DD."),
        ),
        (
            "example_excludes",
            json!(["^a{1,3}$", "("]),
            Some(
                r"Item 2: Enter a valid regular expression. Inside a character class, write \[ for the character [.",
            ),
        ),
    ] {
        let found = problem_of(key, value.clone())?;

        assert_eq!(found.as_deref(), problem, "{key}={value}");
    }
    Ok(())
}

#[test]
fn a_regular_expression_is_refused_only_when_it_does_not_compile() -> R {
    let valid = [
        "^example-org/.*$",
        "(?!example-)repo",
        "(?<=ab)c",
        "(?P<name>a)(?P=name)",
        r"(a)\1",
        r"foo\Z",
        "a++",
        "a{foo}",
        "a{,3}",
        r"[^\[]+",
        r"\w{900}",
        r"(?=x)((\w{100}){100}){100}",
    ];
    let invalid = [
        "(", ")", "*a", "[a", "[z-a]", "[[]", "[^[]+", r"a\", "(?=a)(b", r"\y",
    ];
    let cases = valid
        .iter()
        .map(|text| (*text, true))
        .chain(invalid.iter().map(|text| (*text, false)));
    for (text, accepted) in cases {
        for (key, value) in [
            ("example_exclude", json!(text)),
            ("example_excludes", json!([text])),
        ] {
            let found = problem_of(key, value)?;

            assert_eq!(found.is_none(), accepted, "{key}={text:?}: {found:?}");
        }
    }
    Ok(())
}

#[test]
fn a_text_in_brackets_is_stored_as_it_is() -> R {
    let entry = entry()?;
    for (key, text) in [
        ("example_filter", r#"["example-org"]"#),
        ("example_token", "[0]"),
        ("example_exclude", "[a-z][0-9]"),
    ] {
        let mut raw = complete();
        raw.insert(key.to_owned(), json!(text));

        let data = Fields::validate(&entry, &raw)
            .map_err(|v| format!("{v:?}"))?
            .encode();

        assert_eq!(data.entries()[key], text.as_bytes(), "{key}");
    }
    Ok(())
}

#[test]
fn the_regular_expressions_of_one_field_stay_inside_their_limit_together() -> R {
    let folded_class = format!("(?i){}", r"[\p{L}]".repeat(584));
    let at_the_limit = format!(
        "{folded_class}{}",
        "x".repeat(4 * 1024 - folded_class.len())
    );
    let over_the_limit = format!("{at_the_limit}x");
    let halves = |last: &str| {
        json!([
            "a".repeat(2 * 1024),
            format!("{}{last}", "b".repeat(2 * 1024))
        ])
    };
    let problem = Some("Enter 4 KiB of regular expressions or less.");
    for (case, key, value, expected) in [
        ("text", "example_exclude", json!(at_the_limit), None),
        (
            "longer text",
            "example_exclude",
            json!(over_the_limit),
            problem,
        ),
        ("item", "example_excludes", json!([at_the_limit]), None),
        (
            "longer item",
            "example_excludes",
            json!([over_the_limit]),
            problem,
        ),
        ("list", "example_excludes", halves(""), None),
        ("longer list", "example_excludes", halves("b"), problem),
    ] {
        assert_eq!(problem_of(key, value)?.as_deref(), expected, "{case}");
    }
    Ok(())
}

#[test]
fn an_empty_stored_value_is_an_absent_value() -> R {
    let entry = entry()?;
    let mut written = Fields::validate(&entry, &complete())
        .map_err(|v| format!("{v:?}"))?
        .encode()
        .entries()
        .clone();
    for key in ["example_page_size", "example_filter", "example_project_ids"] {
        written.insert(key.to_owned(), Vec::new());
    }
    let stored = StoredData::new(written);

    let patched = stored.validate_patch(&entry, &form(json!({"example_label": "abc"})));

    let shown = stored.plain_fields(&entry);
    for key in ["example_page_size", "example_filter", "example_project_ids"] {
        assert!(!shown.contains_key(key), "{key} is shown");
    }
    assert!(patched.is_ok(), "{patched:?}");
    Ok(())
}

#[test]
fn the_values_of_a_form_together_fit_in_one_secret() -> R {
    let keys: Vec<String> = (0..17)
        .map(|index| format!("example_part_{index:02}"))
        .collect();
    let mut entry = entry()?;
    entry.fields = keys
        .iter()
        .map(|key| serde_json::from_value(field(key, "string", false, json!({}))))
        .collect::<Result<_, _>>()?;
    let value = json!("x".repeat(64 * 1024));
    let form_of = |count: usize| -> Map<String, Value> {
        keys.iter()
            .take(count)
            .map(|key| (key.clone(), value.clone()))
            .collect()
    };

    let at_the_limit = Fields::validate(&entry, &form_of(16)).map(|_| ());
    let over_the_limit = Fields::validate(&entry, &form_of(17))
        .err()
        .ok_or("17 values of 64 KiB must be refused")?;

    assert!(at_the_limit.is_ok(), "{at_the_limit:?}");
    let fields: Vec<&str> = over_the_limit.iter().map(|v| v.field.as_str()).collect();
    assert_eq!(fields, ["fields"]);
    Ok(())
}

const RULE_SENTENCE: &str = "On tracker.example.com, enter a label or a filter.";

fn entry_with_rule() -> Result<CatalogEntry, Box<dyn std::error::Error>> {
    let mut entry = entry()?;
    entry.rules = vec![Rule::compile(RuleText {
        field: "example_label".to_owned(),
        message: RULE_SENTENCE.to_owned(),
        schema: json!({
            "if": {"properties": {"example_url": {"pattern": r"^https://tracker\.example\.com$"}}},
            "then": {"anyOf": [{"required": ["example_label"]}, {"required": ["example_filter"]}]},
        }),
    })?];
    Ok(entry)
}

fn found(result: Result<Fields, Vec<Violation>>) -> Vec<(String, String)> {
    result
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(|violation| (violation.field, violation.problem))
        .collect()
}

fn sentence() -> Vec<(String, String)> {
    vec![("example_label".to_owned(), RULE_SENTENCE.to_owned())]
}

#[test]
fn a_create_that_breaks_a_rule_gets_the_sentence_on_the_field_of_the_rule() -> R {
    let entry = entry_with_rule()?;

    for (case, extra, expected) in [
        ("no value", json!({}), sentence()),
        ("empty text", json!({"example_label": ""}), sentence()),
        ("only spaces", json!({"example_filter": "  "}), sentence()),
        ("null", json!({"example_label": null}), sentence()),
        ("one value", json!({"example_filter": "open"}), Vec::new()),
        (
            "another address",
            json!({"example_url": "https://tracker.example.org"}),
            Vec::new(),
        ),
    ] {
        let mut raw = complete();
        raw.extend(form(extra));

        assert_eq!(found(Fields::validate(&entry, &raw)), expected, "{case}");
    }
    Ok(())
}

#[test]
fn a_change_is_checked_on_the_stored_values_with_the_change_over_them() -> R {
    let entry = entry_with_rule()?;
    let mut saved = complete();
    saved.insert("example_filter".to_owned(), json!("open"));
    let saved = Fields::validate(&entry, &saved)
        .map_err(|v| format!("{v:?}"))?
        .encode();
    let stored = StoredData::new(saved.entries().clone());

    for (case, patch, expected) in [
        (
            "removes the last value",
            json!({"example_filter": null}),
            sentence(),
        ),
        (
            "empties the last value",
            json!({"example_filter": ""}),
            sentence(),
        ),
        (
            "moves the value",
            json!({"example_filter": null, "example_label": "abc"}),
            Vec::new(),
        ),
        (
            "changes another field",
            json!({"example_page_size": 50}),
            Vec::new(),
        ),
    ] {
        assert_eq!(
            found(stored.validate_patch(&entry, &form(patch))),
            expected,
            "{case}"
        );
    }
    Ok(())
}

#[test]
fn a_rule_does_not_run_while_a_field_is_not_valid() -> R {
    let mut raw = complete();
    raw.insert("example_page_size".to_owned(), json!(0));

    let fields: Vec<String> = found(Fields::validate(&entry_with_rule()?, &raw))
        .into_iter()
        .map(|(field, _)| field)
        .collect();

    assert_eq!(fields, ["example_page_size"]);
    Ok(())
}

#[test]
fn a_rule_never_sees_a_secret() -> R {
    let mut entry = entry()?;
    entry.rules = vec![Rule::compile(RuleText {
        field: "example_label".to_owned(),
        message: RULE_SENTENCE.to_owned(),
        schema: json!({"not": {"required": ["example_token"]}}),
    })?];

    assert_eq!(found(Fields::validate(&entry, &complete())), Vec::new());
    Ok(())
}
