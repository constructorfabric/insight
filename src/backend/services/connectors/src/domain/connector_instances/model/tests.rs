use super::{DisplayName, Reason, Revision, SourceId};

#[test]
fn a_source_id_is_a_label_of_63_characters_or_fewer() {
    let longest = "a".repeat(63);
    for (raw, accepted) in [
        ("github-main", true),
        ("main", true),
        (longest.as_str(), true),
        (&"a".repeat(64), false),
        ("GitHub-main", false),
        ("github_main", false),
        ("-main", false),
        ("main-", false),
        ("github.main", false),
        ("", false),
    ] {
        assert_eq!(SourceId::parse(raw).is_some(), accepted, "{raw:?}");
    }
}

#[test]
fn a_default_source_id_joins_the_connector_and_the_slug_of_the_display_name() {
    for (connector, display, expected) in [
        ("github", "Example Org", "github-example-org"),
        ("jira", "  Jira -- Main!  ", "jira-jira-main"),
        ("jira", "Жира", "jira"),
        (
            "claude-team",
            &"Very long name ".repeat(6),
            "claude-team-very-long-name-very-long-name-very-long-name-very-l",
        ),
    ] {
        let display = DisplayName::parse(display).map(|name| SourceId::derive(connector, &name));
        assert_eq!(
            display
                .flatten()
                .map(|id| id.as_str().to_owned())
                .as_deref(),
            Some(expected),
            "{connector}"
        );
    }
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

#[test]
fn a_reason_never_carries_a_secret_value_of_the_instance() {
    let reason = Reason::scrubbed(
        "401 for token example-token-long at https://example-token@tracker.example.com",
        &["example-token", "example-token-long", ""],
    );

    assert_eq!(
        reason.as_str(),
        "401 for token [hidden] at https://[hidden]@tracker.example.com"
    );
}
