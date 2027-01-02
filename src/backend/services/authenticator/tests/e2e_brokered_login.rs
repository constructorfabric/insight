#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use uuid::Uuid;

fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| panic!("{key} must be set (run-e2e.sh)"))
}

struct Outcome {
    location: String,
    session: Option<String>,
}

async fn sign_in_through(idp_alias: &str, upstream_user: &str) -> Outcome {
    let http = common::client();
    let login = http
        .get(format!("{}/auth/login", env("AUTH_BASE")))
        .send()
        .await
        .unwrap();
    assert_eq!(
        login.status(),
        302,
        "GET /auth/login must redirect to the IdP"
    );
    let authorize = login.headers()[reqwest::header::LOCATION]
        .to_str()
        .unwrap()
        .to_owned();

    let callback = common::broker::authorize(&authorize, idp_alias, upstream_user).await;
    let cb = http.get(&callback).send().await.unwrap();
    assert_eq!(cb.status(), 302, "the callback must redirect");
    Outcome {
        location: cb.headers()[reqwest::header::LOCATION]
            .to_str()
            .unwrap()
            .to_owned(),
        session: common::kc::session_cookie(&cb),
    }
}

async fn gateway_claims(session: &str) -> serde_json::Value {
    let authz = common::client()
        .get(format!("{}/internal/authz", env("AUTH_BASE")))
        .header(reqwest::header::COOKIE, format!("__Host-sid={session}"))
        .send()
        .await
        .unwrap();
    assert_eq!(authz.status(), 200, "the session must exchange for a JWT");
    let bearer = authz.headers()["x-gateway-jwt"].to_str().unwrap();
    let payload = bearer.split('.').nth(1).unwrap();
    serde_json::from_slice(&B64.decode(payload).unwrap()).unwrap()
}

async fn bind(source_type: &str, external_id: &str, person: Uuid) {
    let resp = common::client()
        .post(format!("{}/__test/bind", env("IDENTITY_BASE")))
        .query(&[
            ("source_type", source_type),
            ("external_id", external_id),
            ("person_id", &person.to_string()),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 204, "the identity stub must bind the id");
}

#[tokio::test]
#[ignore = "requires the e2e stack with a brokered realm (run-e2e.sh)"]
async fn a_person_signs_in_through_two_brokered_idps_as_one_person() {
    let person = Uuid::now_v7();
    let logins = [
        ("corp", "corp-directory", "corp-user@example.com"),
        ("social", "social-directory", "social-user@example.org"),
    ];
    for (_, source_type, upstream_user) in logins {
        let upstream_id =
            common::kc::user_id_in(&env("E2E_KC_UPSTREAM_REALM"), upstream_user).await;
        bind(source_type, &upstream_id, person).await;
    }

    for (idp_alias, _, upstream_user) in logins {
        let outcome = sign_in_through(idp_alias, upstream_user).await;
        let session = outcome.session.unwrap_or_else(|| {
            panic!(
                "a login through {idp_alias} must get a session, went to {}",
                outcome.location
            )
        });

        let claims = gateway_claims(&session).await;
        assert_eq!(
            claims["sub"],
            person.to_string(),
            "a login through {idp_alias} must resolve the bound person"
        );
        assert_eq!(
            claims["tenant_id"],
            env("E2E_TENANT_ID"),
            "a login through {idp_alias} must carry the tenant its IdP pins"
        );
    }
}

#[tokio::test]
#[ignore = "requires the e2e stack with a brokered realm (run-e2e.sh)"]
async fn a_login_through_an_idp_the_map_does_not_name_is_refused() {
    let outcome = sign_in_through("stray", "stray-user@example.net").await;

    assert_eq!(outcome.location, "/?auth_error=access_denied");
    assert!(
        outcome.session.is_none(),
        "a refused login must get no session"
    );
    let log_path = env("AUTH_LOG");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let audited = loop {
        let log = std::fs::read_to_string(&log_path).unwrap();
        let found = log
            .lines()
            .any(|line| line.contains("login_denied_unresolvable_login") && line.contains("stray"));
        if found || std::time::Instant::now() >= deadline {
            break found;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    assert!(
        audited,
        "the refusal must be audited with the alias it refused"
    );
}
