mod common;

use std::collections::HashSet;

use authenticator_sdk::Bearer;
use axum::http::{Method, StatusCode};
use insight_identity::IdentityError;
use serde_json::json;
use uuid::Uuid;

use common::{Call, R, calls, fixed, person, stub};

fn bearer() -> Bearer {
    Bearer::synthetic("Bearer synthetic-token")
}

#[tokio::test]
async fn visible_returns_only_the_ids_identity_returns() -> R {
    let (client, seen) = stub(fixed(StatusCode::OK, json!({ "visible": [person(2)] }))).await;

    let visible = client
        .visible(&bearer(), &[person(1), person(2), person(3)])
        .await?;

    assert_eq!(visible, HashSet::from([person(2)]));
    let seen = calls(&seen);
    assert_eq!(seen[0].method, Method::POST);
    assert_eq!(seen[0].path, "/v1/visible-persons");
    assert_eq!(
        seen[0].authorization.as_deref(),
        Some("Bearer synthetic-token")
    );
    assert_eq!(seen[0].person_ids(), vec![person(1), person(2), person(3)]);
    Ok(())
}

#[tokio::test]
async fn visible_asks_in_batches_of_one_thousand() -> R {
    let echo = |call: &Call| (StatusCode::OK, json!({ "visible": call.person_ids() }));
    let (client, seen) = stub(echo).await;
    let people: Vec<Uuid> = (1..=1001).map(person).collect();

    let visible = client.visible(&bearer(), &people).await?;

    assert_eq!(visible.len(), people.len());
    let sizes: Vec<usize> = calls(&seen)
        .iter()
        .map(|call| call.person_ids().len())
        .collect();
    assert_eq!(sizes, vec![1000, 1]);
    Ok(())
}

#[tokio::test]
async fn visible_asks_nothing_when_given_no_ids() -> R {
    let (client, seen) = stub(fixed(StatusCode::OK, json!({ "visible": [person(1)] }))).await;

    let visible = client.visible(&bearer(), &[]).await?;

    assert!(visible.is_empty());
    assert!(calls(&seen).is_empty());
    Ok(())
}

#[tokio::test]
async fn visible_fails_rather_than_hide_everyone() {
    let cases = [
        ("a refusal", StatusCode::SERVICE_UNAVAILABLE, json!({})),
        (
            "an answer without the field",
            StatusCode::OK,
            json!({ "unexpected": [] }),
        ),
    ];

    for (case, status, body) in cases {
        let (client, _) = stub(fixed(status, body)).await;

        let result = client.visible(&bearer(), &[person(1)]).await;

        assert!(
            matches!(
                result,
                Err(IdentityError::Refused(503) | IdentityError::Malformed(_))
            ),
            "{case}: {result:?}"
        );
    }
}

#[tokio::test]
async fn a_person_is_known_only_when_the_search_lists_that_person() -> R {
    let cases = [
        (
            "listed",
            json!({ "items": [{ "person_id": person(1) }] }),
            true,
        ),
        (
            "someone else",
            json!({ "items": [{ "person_id": person(2) }] }),
            false,
        ),
        ("nobody", json!({ "items": [] }), false),
    ];

    for (case, body, expected) in cases {
        let (client, seen) = stub(fixed(StatusCode::OK, body)).await;

        let known = client.knows(&bearer(), person(1)).await?;

        assert_eq!(known, expected, "{case}");
        let seen = calls(&seen);
        assert_eq!(seen[0].path, "/v1/persons", "{case}");
        assert_eq!(
            seen[0].param("q"),
            Some(person(1).to_string().as_str()),
            "{case}"
        );
        assert_eq!(seen[0].param("limit"), Some("1"), "{case}");
    }
    Ok(())
}
