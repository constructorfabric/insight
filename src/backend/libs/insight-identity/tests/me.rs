mod common;

use authenticator_sdk::Bearer;
use axum::http::StatusCode;
use insight_identity::{ADMIN_ROLE_ID, IdentityClient, IdentityError};
use serde_json::json;

use common::{R, calls, fixed, person, stub, stub_at};

#[test]
fn the_admin_role_id_matches_the_identity_services_own_constant() {
    assert_eq!(
        ADMIN_ROLE_ID.to_string(),
        "a4d11000-0000-4000-8000-000000000001"
    );
}

#[test]
fn an_unset_url_is_not_configured() -> R {
    assert!(!IdentityClient::new("")?.is_configured());
    assert!(IdentityClient::new("http://identity:8082/")?.is_configured());
    Ok(())
}

#[tokio::test]
async fn the_roles_a_caller_holds_decide_whether_it_is_an_administrator() -> R {
    let cases = [
        ("the admin role", ADMIN_ROLE_ID, true),
        ("another role", person(9), false),
    ];

    for (case, role, expected) in cases {
        let (client, seen) = stub(fixed(
            StatusCode::OK,
            json!({ "person_id": person(1), "roles": [{ "role_id": role }] }),
        ))
        .await;

        let me = client.me(&Bearer::synthetic("Bearer caller-token")).await?;

        assert_eq!(me.person_id, person(1), "{case}");
        assert_eq!(me.is_admin, expected, "{case}");
        let seen = calls(&seen);
        assert_eq!(seen[0].path, "/v1/me", "{case}");
        assert_eq!(
            seen[0].authorization.as_deref(),
            Some("Bearer caller-token"),
            "identity resolves the caller from this header, so it is forwarded verbatim"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_trailing_slash_does_not_double_up_in_the_path() -> R {
    let (client, seen) = stub_at(
        fixed(
            StatusCode::OK,
            json!({ "person_id": person(1), "roles": [] }),
        ),
        "/",
    )
    .await;

    client.me(&Bearer::synthetic("Bearer t")).await?;

    assert_eq!(calls(&seen)[0].path, "/v1/me");
    Ok(())
}

#[tokio::test]
async fn an_answer_without_the_person_is_an_error() {
    let (client, _) = stub(fixed(StatusCode::OK, json!({ "roles": [] }))).await;

    let result = client.me(&Bearer::synthetic("Bearer t")).await;

    assert!(
        matches!(result, Err(IdentityError::Malformed(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_refused_token_is_about_the_caller() {
    let (client, _) = stub(fixed(StatusCode::UNAUTHORIZED, json!({}))).await;

    let result = client.me(&Bearer::synthetic("Bearer t")).await;

    assert!(
        result
            .as_ref()
            .is_err_and(IdentityError::is_about_the_caller),
        "{result:?}"
    );
}

#[tokio::test]
async fn the_admin_check_reads_only_the_roles() -> R {
    let (client, _) = stub(fixed(
        StatusCode::OK,
        json!({ "roles": [{ "role_id": ADMIN_ROLE_ID }] }),
    ))
    .await;

    assert!(client.is_admin(&Bearer::synthetic("Bearer t")).await?);
    Ok(())
}

#[tokio::test]
async fn a_body_over_the_size_limit_is_refused_unread() -> R {
    let padding = "x".repeat(9 * 1024 * 1024);
    let (client, _) = stub(move |_: &common::Call| {
        (
            StatusCode::OK,
            json!({ "person_id": person(1), "roles": [], "padding": padding }),
        )
    })
    .await;

    let answer = client.me(&Bearer::synthetic("Bearer t")).await;

    assert!(matches!(answer, Err(IdentityError::TooLarge)), "{answer:?}");
    Ok(())
}

#[tokio::test]
async fn a_redirect_is_not_followed_with_the_callers_bearer() -> R {
    let followed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hit = std::sync::Arc::clone(&followed);
    let app = axum::Router::new()
        .route(
            "/v1/me",
            axum::routing::get(|| async { axum::response::Redirect::temporary("/followed") }),
        )
        .route(
            "/followed",
            axum::routing::get(move || {
                hit.store(true, std::sync::atomic::Ordering::SeqCst);
                async { axum::Json(json!({ "person_id": person(1), "roles": [] })) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move { axum::serve(listener, app).await });
    let client = IdentityClient::new(&format!("http://{address}"))?;

    let answer = client.me(&Bearer::synthetic("Bearer t")).await;

    assert!(
        matches!(answer, Err(IdentityError::Refused(307))),
        "{answer:?}"
    );
    assert!(
        !followed.load(std::sync::atomic::Ordering::SeqCst),
        "the bearer must not reach the redirect target"
    );
    Ok(())
}
