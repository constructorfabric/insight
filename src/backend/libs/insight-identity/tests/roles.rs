mod common;

use authenticator_sdk::Bearer;
use axum::http::StatusCode;
use insight_identity::{ADMIN_ROLE_ID, IdentityError};
use serde_json::{Value, json};
use uuid::Uuid;

use common::{R, calls, fixed, person, stub};

fn bearer() -> Bearer {
    Bearer::synthetic("Bearer synthetic-token")
}

fn assignments(people: &[Uuid]) -> Value {
    let items: Vec<Value> = people
        .iter()
        .map(|id| json!({ "person_id": id, "role_id": ADMIN_ROLE_ID }))
        .collect();

    json!({ "items": items, "next_cursor": null })
}

#[tokio::test]
async fn a_listing_of_administrators_names_each_person_once_in_order() -> R {
    let (client, seen) = stub(fixed(
        StatusCode::OK,
        assignments(&[person(2), person(1), person(2)]),
    ))
    .await;

    let admins = client.admins(&bearer()).await?;

    assert_eq!(admins, vec![person(1), person(2)]);
    let seen = calls(&seen);
    assert_eq!(seen[0].path, "/v1/person-roles");
    assert_eq!(
        seen[0].param("role"),
        Some(ADMIN_ROLE_ID.to_string().as_str())
    );
    assert_eq!(seen[0].param("active"), Some("true"));
    assert_eq!(seen[0].param("limit"), Some("500"));
    Ok(())
}

#[tokio::test]
async fn a_full_page_of_administrators_is_refused_as_possibly_cut_short() {
    let cases = [(499, false), (500, true), (0, false)];

    for (count, truncated) in cases {
        let people = vec![person(7); count];
        let (client, _) = stub(fixed(StatusCode::OK, assignments(&people))).await;

        let answered = client.admins(&bearer()).await;

        assert_eq!(
            matches!(answered, Err(IdentityError::Truncated)),
            truncated,
            "for {count} assignments: {answered:?}"
        );
    }
}

#[tokio::test]
async fn a_person_holds_admin_only_when_an_assignment_names_that_person() -> R {
    let cases = [
        ("assigned", vec![person(1)], true),
        ("someone else assigned", vec![person(2)], false),
        ("nobody assigned", vec![], false),
    ];

    for (case, people, expected) in cases {
        let (client, seen) = stub(fixed(StatusCode::OK, assignments(&people))).await;

        let holds = client.holds_admin(&bearer(), person(1)).await?;

        assert_eq!(holds, expected, "{case}");
        let seen = calls(&seen);
        assert_eq!(
            seen[0].param("person"),
            Some(person(1).to_string().as_str()),
            "{case}"
        );
        assert_eq!(
            seen[0].param("role"),
            Some(ADMIN_ROLE_ID.to_string().as_str()),
            "{case}"
        );
        assert_eq!(seen[0].param("active"), Some("true"), "{case}");
    }
    Ok(())
}

#[tokio::test]
async fn a_refused_role_read_is_returned() {
    let (client, _) = stub(fixed(StatusCode::SERVICE_UNAVAILABLE, json!({}))).await;

    let result = client.holds_admin(&bearer(), person(1)).await;

    assert!(
        matches!(result, Err(IdentityError::Refused(503))),
        "{result:?}"
    );
}
