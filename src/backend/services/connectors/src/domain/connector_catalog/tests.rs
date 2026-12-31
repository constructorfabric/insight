use serde_json::{Value, json};

use super::{ConnectorCatalog, LoadError, load, parse};

type R = Result<(), Box<dyn std::error::Error>>;

fn names(catalog: &ConnectorCatalog) -> Vec<&str> {
    catalog
        .connectors
        .iter()
        .map(|entry| entry.name.as_str())
        .collect()
}

fn catalog_with_rule(schema: &Value) -> String {
    json!({"connectors": [{
        "name": "example", "title": "Example", "area": "task-tracking", "readme": null,
        "schedule": [], "ui_supported": true, "bundled_connectors": [], "fields": [],
        "rules": [{
            "field": "example_groups",
            "message": "Enter at least one group.",
            "schema": schema,
        }],
    }]})
    .to_string()
}

#[test]
fn a_rule_that_does_not_compile_stops_the_load_and_names_its_connector() {
    let loaded = parse(&catalog_with_rule(&json!({"required": "example_groups"})));

    assert!(
        matches!(
            &loaded,
            Err(LoadError::Rule { connector, field, .. })
                if connector == "example" && field == "example_groups"
        ),
        "{loaded:?}"
    );
}

#[test]
fn the_catalog_response_does_not_carry_the_rules() -> R {
    let catalog = parse(&catalog_with_rule(&json!({"required": ["example_groups"]})))?;

    assert_eq!(catalog.connectors[0].rules.len(), 1);
    let served = serde_json::to_value(&catalog)?;
    assert!(served["connectors"][0].get("rules").is_none(), "{served}");
    Ok(())
}

#[test]
fn every_connector_the_portal_can_draw_has_a_form_field() -> R {
    let catalog = load(true)?;

    for entry in catalog.connectors.iter().filter(|entry| entry.ui_supported) {
        assert!(!entry.fields.is_empty(), "{} has no form field", entry.name);
    }
    Ok(())
}

#[test]
fn zoom_brings_zoom_joined_which_has_no_entry_of_its_own() -> R {
    let catalog = load(true)?;

    let zoom = catalog
        .connectors
        .iter()
        .find(|entry| entry.name == "zoom")
        .ok_or("zoom has no entry")?;
    assert_eq!(
        zoom.bundled_connectors
            .iter()
            .map(|bundled| (bundled.name.as_str(), bundled.title.as_str()))
            .collect::<Vec<_>>(),
        [("zoom-joined", "Zoom Joined Meetings")]
    );
    assert!(!names(&catalog).contains(&"zoom-joined"));
    Ok(())
}

#[test]
fn github_brings_github_directory_which_has_no_entry_of_its_own() -> R {
    let catalog = load(true)?;

    let github = catalog
        .connectors
        .iter()
        .find(|entry| entry.name == "github")
        .ok_or("github has no entry")?;
    assert_eq!(
        github
            .bundled_connectors
            .iter()
            .map(|bundled| (bundled.name.as_str(), bundled.title.as_str()))
            .collect::<Vec<_>>(),
        [("github-directory", "GitHub Directory")]
    );
    assert!(!names(&catalog).contains(&"github-directory"));
    Ok(())
}

#[test]
fn a_field_serves_the_limits_its_connector_enforces_and_omits_the_absent_ones() -> R {
    let catalog = load(true)?;
    let zoom = catalog
        .connectors
        .iter()
        .find(|entry| entry.name == "zoom")
        .ok_or("zoom has no entry")?;
    let page_size = zoom
        .fields
        .iter()
        .find(|field| field.key == "page_size")
        .ok_or("zoom has no page_size field")?;

    let served = serde_json::to_value(page_size)?;

    assert_eq!(served["minimum"], 1);
    assert_eq!(served["maximum"], 300);
    for absent in [
        "multiline",
        "min_length",
        "max_length",
        "min_items",
        "max_items",
    ] {
        assert!(served.get(absent).is_none(), "page_size serves {absent}");
    }
    Ok(())
}

#[test]
fn the_mock_connector_is_offered_only_with_the_dev_flag() -> R {
    for (show_mock, offered) in [(false, false), (true, true)] {
        let catalog = load(show_mock)?;

        assert_eq!(
            names(&catalog).contains(&"mock"),
            offered,
            "show_mock={show_mock}"
        );
        assert!(
            names(&catalog).contains(&"github"),
            "show_mock={show_mock} must keep the other connectors"
        );
    }
    Ok(())
}
