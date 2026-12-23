mod common;

use std::collections::HashSet;

use authenticator_sdk::Bearer;
use axum::http::StatusCode;
use insight_identity::{IdentityError, MAX_MATCHES, MAX_ROSTER};
use serde_json::{Value, json};
use uuid::Uuid;

use common::{Call, R, calls, fixed, person, stub};

fn bearer() -> Bearer {
    Bearer::synthetic("Bearer t")
}

fn page(ids: &[Uuid], next: Option<&str>) -> Value {
    let items: Vec<Value> = ids.iter().map(|id| json!({ "person_id": id })).collect();

    json!({ "items": items, "next_cursor": next })
}

fn paged(
    pages: Vec<Value>,
) -> impl Fn(&Call) -> (StatusCode, Value) + Clone + Send + Sync + 'static {
    move |call: &Call| {
        let at = call
            .param("cursor")
            .and_then(|cursor| cursor.parse::<usize>().ok())
            .unwrap_or(0)
            .min(pages.len() - 1);
        (StatusCode::OK, pages[at].clone())
    }
}

#[tokio::test]
async fn people_reads_the_tenant_roster_for_exactly_these_ids_as_the_caller() -> R {
    let (ada, bob) = (person(0xa), person(0xb));
    let (client, seen) = stub(fixed(
        StatusCode::OK,
        json!({
            "items": [{
                "person_id": ada,
                "display_name": "Ada Example",
                "first_name": "Ada",
                "username": "ada",
                "email": "ada@example.com",
                "attributes": {},
                "manager_person_id": null
            }],
            "next_cursor": null
        }),
    ))
    .await;

    let people = client.people(&bearer(), &[ada, bob]).await?;

    assert_eq!(people.len(), 1);
    assert_eq!(people[0].person_id, ada);
    assert_eq!(people[0].display_name.as_deref(), Some("Ada Example"));
    assert_eq!(people[0].username.as_deref(), Some("ada"));
    assert_eq!(people[0].email.as_deref(), Some("ada@example.com"));
    let seen = calls(&seen);
    assert_eq!(seen[0].path, "/v1/people");
    assert_eq!(seen[0].authorization.as_deref(), Some("Bearer t"));
    assert_eq!(seen[0].param("visibility"), Some("tenant"));
    assert_eq!(seen[0].param("ids"), Some(format!("{ada},{bob}").as_str()));
    assert_eq!(seen[0].param("limit"), Some("2"));
    Ok(())
}

#[tokio::test]
async fn nobody_to_name_asks_identity_nothing() -> R {
    let (client, seen) = stub(fixed(StatusCode::OK, json!({ "items": [] }))).await;

    assert!(client.people(&bearer(), &[]).await?.is_empty());
    assert!(calls(&seen).is_empty());
    Ok(())
}

#[tokio::test]
async fn people_asks_for_at_most_the_ids_identity_accepts_in_one_request() -> R {
    let ids: Vec<Uuid> = (1..=201).map(person).collect();
    let (client, seen) = stub(|call: &Call| {
        let asked: Vec<Uuid> = call
            .param("ids")
            .unwrap_or_default()
            .split(',')
            .filter_map(|id| id.parse().ok())
            .collect();
        (StatusCode::OK, page(&asked, None))
    })
    .await;

    let people = client.people(&bearer(), &ids).await?;

    let named: Vec<Uuid> = people.iter().map(|person| person.person_id).collect();
    assert_eq!(named, ids, "every id is named once, in the order asked");
    let sizes: Vec<Option<String>> = calls(&seen)
        .iter()
        .map(|call| call.param("limit").map(str::to_owned))
        .collect();
    assert_eq!(sizes, [Some("200".to_owned()), Some("1".to_owned())]);
    Ok(())
}

#[tokio::test]
async fn a_refused_roster_read_is_an_error() {
    let (client, _) = stub(fixed(StatusCode::FORBIDDEN, json!({}))).await;

    let named = client.people(&bearer(), &[person(1)]).await;
    let roster = client.tenant_roster(&bearer()).await;
    let matching = client.people_matching(&bearer(), "a").await;

    assert!(
        matches!(named, Err(IdentityError::Refused(403))),
        "{named:?}"
    );
    assert!(
        matches!(roster, Err(IdentityError::Refused(403))),
        "{roster:?}"
    );
    assert!(
        matches!(matching, Err(IdentityError::Refused(403))),
        "{matching:?}"
    );
}

#[tokio::test]
async fn the_tenant_roster_reads_every_page() -> R {
    let (client, seen) = stub(paged(vec![
        page(&[person(1)], Some("1")),
        page(&[person(2)], Some("")),
    ]))
    .await;

    let roster = client.tenant_roster(&bearer()).await?;

    let ids: Vec<Uuid> = roster.iter().map(|person| person.person_id).collect();
    assert_eq!(ids, vec![person(1), person(2)]);
    let seen = calls(&seen);
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].param("visibility"), Some("tenant"));
    assert_eq!(seen[0].param("limit"), Some("500"));
    assert_eq!(seen[0].param("cursor"), None);
    assert_eq!(seen[1].param("cursor"), Some("1"));
    Ok(())
}

#[tokio::test]
async fn a_roster_past_the_cap_is_refused_as_cut_short() -> R {
    let full: Vec<Uuid> = (1..=500).map(person).collect();
    let cases = [
        ("exactly the cap", MAX_ROSTER / 500, false),
        ("one page past the cap", MAX_ROSTER / 500 + 1, true),
    ];

    for (case, pages, truncated) in cases {
        let mut listed: Vec<Value> = (1..pages)
            .map(|at| page(&full, Some(&at.to_string())))
            .collect();
        listed.push(page(&full, None));
        let (client, _) = stub(paged(listed)).await;

        let roster = client.tenant_roster(&bearer()).await;

        assert_eq!(
            matches!(roster, Err(IdentityError::Truncated)),
            truncated,
            "{case}: {roster:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_page_that_would_page_forever_ends_every_paged_read_as_cut_short() {
    let cases = [
        (
            "a repeated cursor",
            vec![page(&[person(1)], Some("again")); 3],
            2,
        ),
        (
            "an empty page with a next cursor",
            vec![
                page(&[person(1)], Some("1")),
                page(&[], Some("2")),
                page(&[], Some("3")),
            ],
            2,
        ),
    ];

    for (case, pages, requests) in cases {
        let (client, roster_seen) = stub(paged(pages.clone())).await;
        let roster = client.tenant_roster(&bearer()).await;
        let (client, matching_seen) = stub(paged(pages)).await;
        let matching = client.people_matching(&bearer(), "a").await;

        assert!(
            matches!(roster, Err(IdentityError::Truncated)),
            "{case}: {roster:?}"
        );
        assert!(
            matches!(matching, Err(IdentityError::Truncated)),
            "{case}: {matching:?}"
        );
        assert_eq!(calls(&roster_seen).len(), requests, "{case}");
        assert_eq!(calls(&matching_seen).len(), requests, "{case}");
    }
}

#[tokio::test]
async fn a_search_reads_every_roster_page_with_the_same_query_and_caller() -> R {
    let (client, seen) = stub(paged(vec![
        page(&[person(0xa)], Some("1")),
        page(&[person(0xb)], None),
    ]))
    .await;

    let found = client.people_matching(&bearer(), "Example").await?;

    assert_eq!(found, vec![person(0xa), person(0xb)]);
    let seen = calls(&seen);
    for call in &seen {
        assert_eq!(call.authorization.as_deref(), Some("Bearer t"));
        assert_eq!(call.param("q"), Some("Example"));
        assert_eq!(call.param("visibility"), Some("tenant"));
    }
    assert_eq!(seen[1].param("cursor"), Some("1"));
    Ok(())
}

#[tokio::test]
async fn a_search_stops_at_the_matches_one_query_can_carry() -> R {
    let pages: Vec<Value> = (1..=MAX_MATCHES / 500 + 1)
        .map(|at| {
            let people: Vec<Uuid> = (1..=500).map(|n| person(at as u128 * 1_000 + n)).collect();
            page(&people, Some(&at.to_string()))
        })
        .collect();
    let (client, seen) = stub(paged(pages)).await;

    let found = client.people_matching(&bearer(), "a").await?;

    assert_eq!(found.len(), MAX_MATCHES);
    assert_eq!(found.iter().collect::<HashSet<_>>().len(), MAX_MATCHES);
    assert_eq!(calls(&seen).len(), MAX_MATCHES / 500);
    Ok(())
}

#[tokio::test]
async fn a_search_with_no_match_is_empty() -> R {
    let (client, seen) = stub(fixed(StatusCode::OK, page(&[], None))).await;

    let found = client.people_matching(&bearer(), "a").await?;

    assert!(found.is_empty());
    assert_eq!(calls(&seen).len(), 1);
    Ok(())
}
