use super::{ConnectorCatalog, load};

type R = Result<(), Box<dyn std::error::Error>>;

const INJECTED_FIELDS: [&str; 4] = [
    "insight_tenant_id",
    "insight_source_id",
    "git_proxy_url",
    "git_proxy_token",
];

fn names(catalog: &ConnectorCatalog) -> Vec<&str> {
    catalog
        .connectors
        .iter()
        .map(|entry| entry.name.as_str())
        .collect()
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
fn no_field_that_reconcile_injects_reaches_the_catalog() -> R {
    let catalog = load(true)?;

    for entry in &catalog.connectors {
        for field in &entry.fields {
            assert!(
                !INJECTED_FIELDS.contains(&field.key.as_str()),
                "{} offers the injected field {}",
                entry.name,
                field.key
            );
        }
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
    assert_eq!(zoom.bundled_connectors, ["zoom-joined"]);
    assert!(!names(&catalog).contains(&"zoom-joined"));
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
