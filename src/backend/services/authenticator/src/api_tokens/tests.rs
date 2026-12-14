use chrono::{Duration, TimeZone as _, Utc};
use secrecy::ExposeSecret as _;

use super::*;

type R = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_minted_token_is_stored_as_its_key_derived_hash() -> R {
    let minted = mint()?;

    let derived = TokenHash::derive(minted.token_id, minted.token.expose_secret());

    assert_eq!(derived, minted.hash);
    assert!(derived.matches(minted.hash.as_bytes()));
    Ok(())
}

#[test]
fn the_same_token_under_another_key_id_derives_another_hash() -> R {
    let minted = mint()?;

    let elsewhere = TokenHash::derive(uuid::Uuid::now_v7(), minted.token.expose_secret());

    assert!(!elsewhere.matches(minted.hash.as_bytes()));
    Ok(())
}

#[test]
fn two_mints_never_share_a_token() -> R {
    let first = mint()?;
    let second = mint()?;

    assert_ne!(first.token.expose_secret(), second.token.expose_secret());
    assert_ne!(first.hash, second.hash);
    Ok(())
}

#[test]
fn a_label_is_trimmed_and_must_hold_text_within_its_column() {
    let at_budget = "x".repeat(api_token_schema::LABEL_CHARS);
    let over_budget = "x".repeat(api_token_schema::LABEL_CHARS + 1);
    let multibyte_at_budget = "é".repeat(api_token_schema::LABEL_CHARS);

    for (raw, expected) in [
        ("  laptop  ", Ok("laptop")),
        (at_budget.as_str(), Ok(at_budget.as_str())),
        (
            multibyte_at_budget.as_str(),
            Ok(multibyte_at_budget.as_str()),
        ),
        ("lap\ntop", Err(LabelRejected::ControlCharacter)),
        ("lap\u{7}top", Err(LabelRejected::ControlCharacter)),
        ("", Err(LabelRejected::Empty)),
        ("   ", Err(LabelRejected::Empty)),
        (over_budget.as_str(), Err(LabelRejected::TooLong)),
    ] {
        let parsed = TokenLabel::parse(raw);
        assert_eq!(
            parsed.as_ref().map(TokenLabel::as_str).map_err(|e| *e),
            expected,
            "label case: {raw:?}"
        );
    }
}

#[test]
fn only_a_token_in_the_v1_format_yields_its_key_id() -> R {
    let minted = mint()?;
    assert_eq!(
        presented_key_id(minted.token.expose_secret()),
        Some(minted.token_id)
    );
    assert!(minted.token.expose_secret().starts_with("iapi_v1_"));

    let key = "0123456789abcdef0123456789abcdef";
    let secret = "a".repeat(43);
    for (candidate, expected) in [
        (format!("iapi_v1_{key}.{secret}"), true),
        (format!("iapi_v1_{key}.{}", "a".repeat(42)), false),
        (format!("iapi_v1_{key}.{}", "a".repeat(44)), false),
        (format!("iapi_v1_{key}.{}+", "a".repeat(42)), false),
        (format!("iapi_v1_{}.{secret}", key.to_uppercase()), false),
        (format!("iapi_v1_{}.{secret}", &key[1..]), false),
        (format!("iapi_v2_{key}.{secret}"), false),
        (format!("iapi_v1_{key}{secret}"), false),
        (format!("iapi_{secret}"), false),
        (
            "synthetic-instance-token-0123456789abcdef".to_owned(),
            false,
        ),
    ] {
        assert_eq!(
            presented_key_id(&candidate).is_some(),
            expected,
            "candidate: {candidate}"
        );
    }
    Ok(())
}

#[test]
fn the_hint_shows_the_start_and_the_end_of_the_token_only() -> R {
    let minted = mint()?;
    let token = minted.token.expose_secret();

    let head = &token[..14];
    let tail = &token[token.len() - 4..];

    assert_eq!(minted.hint, format!("{head}******{tail}"));
    assert!(head.starts_with("iapi_v1_"), "hint: {}", minted.hint);
    Ok(())
}

#[test]
fn a_lifetime_is_required_and_runs_from_one_day_to_the_maximum() -> R {
    let created = Utc
        .with_ymd_and_hms(2026, 11, 19, 10, 0, 0)
        .single()
        .ok_or("synthetic date")?;
    assert_eq!(
        TokenLifetime::parse(30)?.expiry_from(created),
        created + Duration::days(30)
    );

    for days in [0, -1, MAX_LIFETIME_DAYS + 1] {
        assert_eq!(
            TokenLifetime::parse(days),
            Err(LifetimeRejected),
            "days: {days}"
        );
    }
    for days in [1, MAX_LIFETIME_DAYS] {
        assert!(TokenLifetime::parse(days).is_ok(), "days: {days}");
    }
    Ok(())
}

#[test]
fn a_page_cursor_survives_a_round_trip_and_garbage_is_rejected() -> R {
    let cursor = PageCursor {
        created_at: Utc
            .with_ymd_and_hms(2026, 11, 19, 10, 0, 0)
            .single()
            .ok_or("synthetic date")?,
        id: uuid::Uuid::from_u128(7),
    };

    assert_eq!(PageCursor::decode(&cursor.encode()), Some(cursor));
    for garbage in ["", "!!", "bm90LWEtY3Vyc29y", "MTp4"] {
        assert_eq!(PageCursor::decode(garbage), None, "cursor: {garbage:?}");
    }
    Ok(())
}

#[test]
fn a_create_request_names_known_scopes_and_at_least_one() {
    use scope::{ScopesRejected, TokenScopes};

    let cases: [(&[&str], Result<&str, ScopesRejected>); 5] = [
        (&["v3:api"], Ok("v3:api")),
        (
            &["v3:data-write", "sql:read", "v3:api"],
            Ok("sql:read v3:api v3:data-write"),
        ),
        (&["v3:mcp", "v3:mcp"], Ok("v3:mcp")),
        (&[], Err(ScopesRejected::Empty)),
        (
            &["v3:api", "analytics:mcp"],
            Err(ScopesRejected::Unknown("analytics:mcp".to_owned())),
        ),
    ];

    for (raw, expected) in cases {
        let parsed = TokenScopes::parse(raw).map(|scopes| scopes.to_column());
        assert_eq!(
            parsed,
            expected.map(str::to_owned),
            "should parse as expected: {raw:?}"
        );
    }
}

#[test]
fn a_stored_scope_the_service_no_longer_knows_grants_nothing() {
    let scopes = scope::TokenScopes::from_column("sql:read retired:scope v3:api");

    assert_eq!(scopes.to_column(), "sql:read v3:api");
    assert!(scopes.holds(scope::TokenScope::V3Api));
    assert!(!scopes.holds(scope::TokenScope::V3Mcp));
}
