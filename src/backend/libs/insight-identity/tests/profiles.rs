mod common;

use authenticator_sdk::Bearer;
use axum::http::StatusCode;
use insight_identity::IdentityError;
use serde_json::json;
use uuid::Uuid;

use common::{Call, R, calls, fixed, person, stub};

fn bearer() -> Bearer {
    Bearer::synthetic("Bearer caller-token")
}

#[tokio::test]
async fn profiles_carry_attributes_and_the_supervisor() -> R {
    let (client, seen) = stub(fixed(
        StatusCode::OK,
        json!({
            "profiles": [{
                "person_id": person(0xa),
                "attributes": { "display_name": "Example User", "department": "Engineering" },
                "supervisor": {
                    "person_id": person(0xb),
                    "attributes": { "display_name": "Example Manager" }
                },
                "unknown_field": true
            }]
        }),
    ))
    .await;

    let profiles = client.profiles(&bearer(), &[person(0xa)], None).await?;

    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].person_id, person(0xa));
    assert_eq!(
        profiles[0]
            .attributes
            .get("display_name")
            .map(String::as_str),
        Some("Example User")
    );
    assert_eq!(
        profiles[0]
            .supervisor
            .as_ref()
            .map(|supervisor| supervisor.person_id),
        Some(person(0xb))
    );
    let seen = calls(&seen);
    assert_eq!(seen[0].path, "/v1/profiles/batch");
    assert_eq!(
        seen[0].authorization.as_deref(),
        Some("Bearer caller-token")
    );
    assert_eq!(seen[0].body, json!({ "person_ids": [person(0xa)] }));
    Ok(())
}

#[tokio::test]
async fn a_profile_without_attributes_or_supervisor_reads_as_empty() -> R {
    let (client, _) = stub(fixed(
        StatusCode::OK,
        json!({ "profiles": [{ "person_id": person(1) }] }),
    ))
    .await;

    let profiles = client.profiles(&bearer(), &[person(1)], None).await?;

    assert!(profiles[0].attributes.is_empty());
    assert!(profiles[0].supervisor.is_none());
    Ok(())
}

#[tokio::test]
async fn a_source_is_sent_only_when_it_is_not_blank() -> R {
    let cases = [(Some("hr"), Some("hr")), (Some("  "), None), (None, None)];

    for (source, sent) in cases {
        let (client, seen) = stub(fixed(StatusCode::OK, json!({ "profiles": [] }))).await;

        client.profiles(&bearer(), &[person(1)], source).await?;

        assert_eq!(
            calls(&seen)[0].body["source"].as_str(),
            sent,
            "for {source:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn profiles_are_read_in_batches_and_keep_the_request_order() -> R {
    let echo = |call: &Call| {
        let profiles: Vec<_> = call
            .person_ids()
            .into_iter()
            .map(|id| json!({ "person_id": id }))
            .collect();
        (StatusCode::OK, json!({ "profiles": profiles }))
    };
    let (client, seen) = stub(echo).await;
    let people: Vec<Uuid> = (1..=1001).map(person).collect();

    let profiles = client.profiles(&bearer(), &people, None).await?;

    let read: Vec<Uuid> = profiles.iter().map(|profile| profile.person_id).collect();
    assert_eq!(read, people);
    assert_eq!(
        calls(&seen).len(),
        2,
        "1001 people take two batches of 1000"
    );
    Ok(())
}

#[tokio::test]
async fn a_refused_or_malformed_profile_read_is_an_error() {
    let cases = [
        ("a refusal", StatusCode::SERVICE_UNAVAILABLE, json!({})),
        (
            "a profile without a person",
            StatusCode::OK,
            json!({ "profiles": [{}] }),
        ),
    ];

    for (case, status, body) in cases {
        let (client, _) = stub(fixed(status, body)).await;

        let result = client.profiles(&bearer(), &[person(1)], None).await;

        assert!(
            matches!(
                result,
                Err(IdentityError::Refused(503) | IdentityError::Malformed(_))
            ),
            "{case}: {result:?}"
        );
    }
}
