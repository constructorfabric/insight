#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use chrono::{Duration, Utc};
use common::api_token::{active_token, set_roles, store_scoped_token};
use toolkit_security::crypto::hash::Sha256;
use uuid::Uuid;

const COOKIE: &str = "__Host-sid";
const HOST_A: &str = "tenant-a.example";
const HOST_B: &str = "tenant-b.example";
const UNKNOWN_HOST: &str = "unknown.example";
const GATEWAY_HOST: &str = "X-Gateway-Host";
const REDIRECT_URI: &str = "http://127.0.0.1:3210/callback";
const VERIFIER: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~";

fn env(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_owned())
}

fn auth_base() -> String {
    env("AUTH_BASE", "http://localhost:8087")
}

fn tenant_of(host: &str) -> Uuid {
    let (key, default) = match host {
        HOST_A => ("E2E_TENANT_A", "00000000-df51-5b42-9538-d2b56b7ee953"),
        _ => ("E2E_TENANT_B", "00000000-0000-4000-8000-00000000000b"),
    };
    env(key, default).parse().unwrap()
}

fn other(host: &str) -> &'static str {
    if host == HOST_A { HOST_B } else { HOST_A }
}

fn mcp_resource(host: &str) -> String {
    let port = reqwest::Url::parse(&auth_base()).unwrap().port().unwrap();
    format!("http://{host}:{port}/mcp")
}

fn cookie_from(resp: &reqwest::Response) -> Option<String> {
    for hv in resp.headers().get_all(reqwest::header::SET_COOKIE) {
        let raw = hv.to_str().ok()?;
        for part in raw.split(';') {
            if let Some(v) = part.trim().strip_prefix(&format!("{COOKIE}="))
                && !v.is_empty()
            {
                return Some(v.to_owned());
            }
        }
    }
    None
}

struct Admin {
    session: String,
    csrf: String,
}

async fn admin_on(host: &str) -> Admin {
    let token = active_token(tenant_of(host)).await;
    set_roles(token.person_id, "admin").await;
    let http = common::client();

    let login = http
        .post(format!("{}/auth/token-login", auth_base()))
        .header("Host", host)
        .header("Authorization", format!("Bearer {}", token.value))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 204, "an admin token signs in on {host}");
    let session = cookie_from(&login).expect("the sign-in sets the session cookie");

    let csrf = http
        .get(format!("{}/auth/csrf", auth_base()))
        .header("Host", host)
        .header("Cookie", format!("{COOKIE}={session}"))
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap()["csrf_token"]
        .as_str()
        .unwrap()
        .to_owned();
    Admin { session, csrf }
}

async fn session_authz(session: &str, gateway_host: Option<&str>) -> reqwest::StatusCode {
    let mut request = common::client()
        .get(format!("{}/internal/authz", auth_base()))
        .header("Cookie", format!("{COOKIE}={session}"));
    if let Some(host) = gateway_host {
        request = request.header(GATEWAY_HOST, host);
    }
    request.send().await.unwrap().status()
}

async fn api_token_authz(
    token: &str,
    gateway_host: &str,
    resource: Option<&str>,
) -> reqwest::Response {
    let mut query = vec![];
    if let Some(resource) = resource {
        query.push(("resource", resource));
        query.push(("scope", "v3:mcp"));
    }
    common::client()
        .get(format!("{}/internal/api-token/authz", auth_base()))
        .header("Authorization", format!("Bearer {token}"))
        .header(GATEWAY_HOST, gateway_host)
        .query(&query)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn a_session_exchanges_only_on_the_host_of_its_tenant() {
    for home in [HOST_A, HOST_B] {
        let admin = admin_on(home).await;
        let cases = [
            (Some(home), reqwest::StatusCode::OK),
            (Some(other(home)), reqwest::StatusCode::UNAUTHORIZED),
            (Some(UNKNOWN_HOST), reqwest::StatusCode::UNAUTHORIZED),
            (None, reqwest::StatusCode::UNAUTHORIZED),
        ];
        for (gateway_host, expected) in cases {
            assert_eq!(
                session_authz(&admin.session, gateway_host).await,
                expected,
                "session of {home} exchanged for Host {gateway_host:?}"
            );
        }
        assert_eq!(
            session_authz(&admin.session, Some(home)).await,
            reqwest::StatusCode::OK,
            "a refusal on another host does not revoke the session on its own host"
        );
    }
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn a_session_cookie_opens_no_auth_endpoint_on_another_host() {
    let admin = admin_on(HOST_A).await;
    let http = common::client();

    for (method, path) in [
        (reqwest::Method::GET, "/auth/me"),
        (reqwest::Method::GET, "/auth/csrf"),
        (reqwest::Method::GET, "/auth/sessions"),
        (reqwest::Method::POST, "/auth/refresh"),
        (reqwest::Method::DELETE, "/auth/sessions"),
    ] {
        let resp = http
            .request(method.clone(), format!("{}{path}", auth_base()))
            .header("Host", HOST_B)
            .header("Cookie", format!("{COOKIE}={}", admin.session))
            .header("X-CSRF-Token", &admin.csrf)
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "{method} {path} with the session of {HOST_A} on {HOST_B}"
        );
    }

    let me = http
        .get(format!("{}/auth/me", auth_base()))
        .header("Host", HOST_A)
        .header("Cookie", format!("{COOKIE}={}", admin.session))
        .send()
        .await
        .unwrap();
    assert_eq!(me.status(), 200, "the session still works on its own host");
}

async fn mcp_token(host: &str) -> common::api_token::Token {
    let token = store_scoped_token(
        tenant_of(host),
        Utc::now() + Duration::days(1),
        "sql:read v3:mcp",
    )
    .await;
    set_roles(token.person_id, "admin").await;
    token
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn an_api_token_exchanges_only_on_the_host_of_its_tenant() {
    for home in [HOST_A, HOST_B] {
        let token = mcp_token(home).await;

        for resource in [None, Some("/mcp/v3")] {
            let own = api_token_authz(&token.value, home, resource).await;
            assert_eq!(own.status(), 200, "token of {home} on {home}, {resource:?}");
            assert_eq!(
                own.headers()["x-gateway-tenant"].to_str().unwrap(),
                tenant_of(home).to_string()
            );
            for host in [other(home), UNKNOWN_HOST] {
                let refused = api_token_authz(&token.value, host, resource).await;
                assert_eq!(
                    refused.status(),
                    401,
                    "token of {home} on {host}, {resource:?}"
                );
                assert!(refused.headers().get("x-gateway-jwt").is_none());
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn an_mcp_personal_token_names_the_resource_of_its_own_host() {
    let token = mcp_token(HOST_A).await;

    let resp = api_token_authz(&token.value, HOST_A, Some("/mcp/v3")).await;
    assert_eq!(resp.status(), 200);
    let claims = jwt_claims(resp.headers()["x-gateway-jwt"].to_str().unwrap());

    assert_eq!(claims["aud"], format!("{}/v3", mcp_resource(HOST_A)));
}

async fn register_client(http: &common::Client, host: &str) -> String {
    let registration = http
        .post(format!("{}/auth/oauth/register", auth_base()))
        .header("Host", host)
        .json(&serde_json::json!({
            "client_name": "Example MCP client",
            "redirect_uris": [REDIRECT_URI],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(registration.status(), 201);
    registration.json::<serde_json::Value>().await.unwrap()["client_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn consent(
    http: &common::Client,
    host: &str,
    session: &str,
    client_id: &str,
    resource: &str,
) -> reqwest::Response {
    let challenge = B64.encode(Sha256::digest(VERIFIER.as_bytes()));
    http.get(format!("{}/auth/oauth/authorize", auth_base()))
        .header("Host", host)
        .header("Cookie", format!("{COOKIE}={session}"))
        .query(&[
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", REDIRECT_URI),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", "cross-host-state"),
            ("resource", resource),
            ("scope", "mcp:query"),
        ])
        .send()
        .await
        .unwrap()
}

fn hidden_request_id(page: &str) -> String {
    let marker = "name=\"request_id\" value=\"";
    let start = page
        .find(marker)
        .expect("the consent page has a request_id")
        + marker.len();
    let end = start + page[start..].find('"').unwrap();
    page[start..end].to_owned()
}

async fn decide(
    http: &common::Client,
    host: &str,
    admin: &Admin,
    request_id: &str,
) -> reqwest::Response {
    http.post(format!("{}/auth/oauth/decision", auth_base()))
        .header("Host", host)
        .header("Cookie", format!("{COOKIE}={}", admin.session))
        .header("X-CSRF-Token", &admin.csrf)
        .form(&[("request_id", request_id), ("decision", "approve")])
        .send()
        .await
        .unwrap()
}

async fn token_request(
    http: &common::Client,
    host: &str,
    form: &(impl serde::Serialize + ?Sized),
) -> reqwest::Response {
    http.post(format!("{}/auth/oauth/token", auth_base()))
        .header("Host", host)
        .form(form)
        .send()
        .await
        .unwrap()
}

async fn code_on_own_host(http: &common::Client, admin: &Admin, client_id: &str) -> String {
    let page = consent(
        http,
        HOST_A,
        &admin.session,
        client_id,
        &mcp_resource(HOST_A),
    )
    .await;
    assert_eq!(
        page.status(),
        200,
        "the admin of {HOST_A} gets the consent page"
    );
    let request_id = hidden_request_id(&page.text().await.unwrap());
    let decision = decide(http, HOST_A, admin, &request_id).await;
    assert_eq!(decision.status(), 200);
    let redirect_to = decision.json::<serde_json::Value>().await.unwrap()["redirect_to"]
        .as_str()
        .unwrap()
        .to_owned();
    reqwest::Url::parse(&redirect_to)
        .unwrap()
        .query_pairs()
        .find_map(|(name, value)| (name == "code").then(|| value.into_owned()))
        .expect("the approval carries a code")
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn the_mcp_metadata_of_each_host_names_that_host() {
    let http = common::client();

    for host in [HOST_A, HOST_B] {
        let metadata: serde_json::Value = http
            .get(format!(
                "{}/.well-known/oauth-protected-resource/mcp",
                auth_base()
            ))
            .header("Host", host)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(metadata["resource"], mcp_resource(host), "{metadata}");
    }

    let unknown = http
        .get(format!(
            "{}/.well-known/oauth-authorization-server",
            auth_base()
        ))
        .header("Host", UNKNOWN_HOST)
        .send()
        .await
        .unwrap();
    assert_eq!(
        unknown.status(),
        404,
        "an unknown host has no authorization server"
    );
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn an_mcp_consent_of_one_tenant_is_never_given_on_another_host() {
    let http = common::client();
    let admin = admin_on(HOST_A).await;
    let client_id = register_client(&http, HOST_A).await;

    let on_b = consent(
        &http,
        HOST_B,
        &admin.session,
        &client_id,
        &mcp_resource(HOST_B),
    )
    .await;
    assert_eq!(
        on_b.status(),
        302,
        "the session of {HOST_A} is no session on {HOST_B}"
    );
    assert!(
        location(&on_b).starts_with(&format!("http://{HOST_B}:")),
        "the sign-in is on {HOST_B} itself"
    );

    let foreign = consent(
        &http,
        HOST_A,
        &admin.session,
        &client_id,
        &mcp_resource(HOST_B),
    )
    .await;
    assert_eq!(
        foreign.status(),
        302,
        "{HOST_A} refuses a resource of {HOST_B}"
    );
    assert!(location(&foreign).contains("error=invalid_target"));

    let page = consent(
        &http,
        HOST_A,
        &admin.session,
        &client_id,
        &mcp_resource(HOST_A),
    )
    .await;
    let request_id = hidden_request_id(&page.text().await.unwrap());
    let decided_on_b = decide(&http, HOST_B, &admin, &request_id).await;
    assert_eq!(
        decided_on_b.status(),
        401,
        "the consent of {HOST_A} on {HOST_B}"
    );
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn an_mcp_code_of_one_host_is_an_invalid_grant_on_another() {
    let http = common::client();
    let admin = admin_on(HOST_A).await;
    let client_id = register_client(&http, HOST_A).await;
    let code = code_on_own_host(&http, &admin, &client_id).await;

    let on_b = token_request(&http, HOST_B, &code_form(&client_id, &code)).await;

    assert_eq!(
        on_b.status(),
        400,
        "a code of {HOST_A} exchanged on {HOST_B}"
    );
    assert_eq!(
        on_b.json::<serde_json::Value>().await.unwrap()["error"],
        "invalid_grant"
    );
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn an_mcp_grant_of_one_host_is_never_refreshed_on_another() {
    let http = common::client();
    let admin = admin_on(HOST_A).await;
    let client_id = register_client(&http, HOST_A).await;
    let code = code_on_own_host(&http, &admin, &client_id).await;
    let issued = token_request(&http, HOST_A, &code_form(&client_id, &code)).await;
    assert_eq!(issued.status(), 200);
    let issued: serde_json::Value = issued.json().await.unwrap();
    let resource_a = mcp_resource(HOST_A);
    assert_eq!(
        jwt_claims(issued["access_token"].as_str().unwrap())["aud"],
        resource_a,
        "the token names the resource of its host"
    );

    let refresh = [
        ("grant_type", "refresh_token"),
        ("client_id", client_id.as_str()),
        ("refresh_token", issued["refresh_token"].as_str().unwrap()),
        ("resource", resource_a.as_str()),
    ];
    let on_b = token_request(&http, HOST_B, &refresh).await;
    assert_eq!(
        on_b.status(),
        400,
        "a grant of {HOST_A} refreshed on {HOST_B}"
    );
    let on_a = token_request(&http, HOST_A, &refresh).await;
    assert_eq!(
        on_a.status(),
        200,
        "the refusal on {HOST_B} does not spend the grant on {HOST_A}"
    );
}

fn location(resp: &reqwest::Response) -> String {
    resp.headers()["location"].to_str().unwrap().to_owned()
}

fn code_form(client_id: &str, code: &str) -> Vec<(&'static str, String)> {
    vec![
        ("grant_type", "authorization_code".to_owned()),
        ("client_id", client_id.to_owned()),
        ("code", code.to_owned()),
        ("redirect_uri", REDIRECT_URI.to_owned()),
        ("code_verifier", VERIFIER.to_owned()),
        ("resource", mcp_resource(HOST_A)),
    ]
}

fn jwt_claims(jwt: &str) -> serde_json::Value {
    let payload = jwt.trim_start_matches("Bearer ").split('.').nth(1).unwrap();
    serde_json::from_slice(&B64.decode(payload).unwrap()).unwrap()
}
