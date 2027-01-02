use std::collections::HashSet;

use super::{DisplayName, Revision, generate_source_id};
use crate::domain::connector_catalog::load;
use crate::domain::connector_schedules::{Instance, Tenant};

#[test]
fn a_generated_source_id_is_valid_for_every_connector_and_never_repeats()
-> Result<(), Box<dyn std::error::Error>> {
    let tenant = Tenant::parse(uuid::Uuid::from_u128(1)).ok_or("tenant")?;
    let catalog = load(true)?;
    let mut seen = HashSet::new();
    for entry in &catalog.connectors {
        for connector in std::iter::once(&entry.name)
            .chain(entry.bundled_connectors.iter().map(|bundled| &bundled.name))
        {
            let source_id = generate_source_id(connector);
            let random = source_id
                .strip_prefix(&format!("{connector}-"))
                .ok_or("prefix")?;
            assert!(
                random.len() == 12 && random.bytes().all(|c| c.is_ascii_hexdigit()),
                "{source_id}"
            );
            Instance::parse(connector, &source_id)
                .map_err(|violation| format!("{source_id}: {violation}"))?
                .workflow_name(tenant)?;
            assert!(seen.insert(source_id), "{connector}");
            assert!(seen.insert(generate_source_id(connector)), "{connector}");
        }
    }
    Ok(())
}

#[test]
fn a_display_name_is_trimmed_text_of_100_characters_or_fewer() {
    assert_eq!(
        DisplayName::parse("  Example  ")
            .map(|n| n.as_str().to_owned())
            .as_deref(),
        Some("Example")
    );
    for raw in ["", "   ", "line\nbreak", &"x".repeat(101)] {
        assert!(DisplayName::parse(raw).is_none(), "{raw:?}");
    }
}

#[test]
fn names_that_differ_only_in_letter_case_or_outer_spaces_are_the_same() {
    for (name, other, same) in [
        ("Example", " eXAMPLE ", true),
        ("Σ", "ς", true),
        ("ΟΔΟΣ", "οδοσ", true),
        ("Example", "Example 2", false),
        ("σ", "ο", false),
    ] {
        for (left, right) in [(name, other), (other, name)] {
            let parsed = DisplayName::parse(left).map(|n| n.is_same_name(right));
            assert_eq!(parsed, Some(same), "{left:?} and {right:?}");
        }
    }
}

#[test]
fn if_match_takes_one_strong_etag() {
    assert_eq!(
        Revision::from_if_match("\"4821\"")
            .map(|r| r.etag())
            .as_deref(),
        Some("\"4821\"")
    );
    for raw in [
        "4821",
        "W/\"4821\"",
        "*",
        "\"\"",
        "\"48 21\"",
        "\"1\", \"2\"",
    ] {
        assert!(Revision::from_if_match(raw).is_none(), "{raw:?}");
    }
}
