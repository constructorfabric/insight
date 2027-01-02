#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

const COOKIE: &str = "__Host-sid";
const HOST_A: &str = "tenant-a.example";
const HOST_B: &str = "tenant-b.example";

fn env(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_owned())
}

fn location_of(resp: &reqwest::Response) -> String {
    resp.headers()[reqwest::header::LOCATION]
        .to_str()
        .unwrap()
        .to_owned()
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

async fn sign_in(login_host: &str, user: &str, callback_host: &str) -> reqwest::Response {
    let auth_base = env("AUTH_BASE", "http://localhost:8087");
    let http = common::client();

    let login = http
        .get(format!("{auth_base}/auth/login?return_to=/dashboard"))
        .header("Host", login_host)
        .send()
        .await
        .unwrap();
    assert_eq!(
        login.status(),
        302,
        "login via {login_host} should redirect"
    );
    let callback = common::kc::authorize(&location_of(&login), user).await;

    http.get(&callback)
        .header("Host", callback_host)
        .send()
        .await
        .unwrap()
}

fn assert_no_session(cb: &reqwest::Response, case: &str) {
    assert_eq!(
        cb.status(),
        302,
        "{case}: the callback redirects to the SPA"
    );
    assert_eq!(
        location_of(cb),
        "/?auth_error=access_denied",
        "{case}: the sign-in must be denied"
    );
    assert!(
        cookie_from(cb).is_none(),
        "{case}: a denied sign-in sets no session cookie"
    );
}

fn audit_log_contains(event: &str, reason: &str) -> bool {
    let log_path = env("AUTH3_LOG", "/tmp/authenticator-e2e-auth3.log");
    let log = std::fs::read_to_string(&log_path)
        .unwrap_or_else(|e| panic!("read authenticator log {log_path}: {e}"));
    log.lines()
        .any(|line| line.contains(event) && line.contains(reason))
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn each_host_selects_the_issuer_of_its_tenant() {
    let auth_base = env("AUTH_BASE", "http://localhost:8087");
    let idp_a = env("E2E_IDP_ISSUER", "http://localhost:8084/realms/insight");
    let idp_b = env("E2E_IDP2_ISSUER", "http://localhost:8084/realms/insight-b");
    let http = common::client();

    for (host, idp) in [(HOST_A, &idp_a), (HOST_B, &idp_b)] {
        let login = http
            .get(format!("{auth_base}/auth/login"))
            .header("Host", host)
            .send()
            .await
            .unwrap();
        assert_eq!(login.status(), 302, "login via {host} should redirect");
        let authorize = location_of(&login);
        assert!(
            authorize.starts_with(idp.as_str()),
            "Host {host} must select issuer {idp}, got {authorize}"
        );
    }
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn a_user_of_the_host_tenant_gets_a_session_on_that_host() {
    let auth_base = env("AUTH_BASE", "http://localhost:8087");
    let user = env("E2E_USER", "dev@company.nonpresent");

    let cb = sign_in(HOST_A, &user, HOST_A).await;
    assert_eq!(cb.status(), 302);
    assert_eq!(location_of(&cb), "/dashboard");
    let token = cookie_from(&cb).expect("callback must set the session cookie");

    let authz = common::client()
        .get(format!("{auth_base}/internal/authz"))
        .header(reqwest::header::COOKIE, format!("{COOKIE}={token}"))
        .header("X-Gateway-Host", HOST_A)
        .send()
        .await
        .unwrap();
    assert_eq!(authz.status(), 200, "the minted session must exchange");
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn a_token_of_another_tenant_gets_no_session_on_the_host() {
    let user = env("E2E_OTHER_TENANT_USER", "other-tenant@example.com");

    let cb = sign_in(HOST_A, &user, HOST_A).await;

    assert_no_session(&cb, "token of tenant B on the host of tenant A");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        audit_log_contains("login_denied_host_binding", "tenant_mismatch"),
        "the cross-tenant denial must emit its audit event"
    );
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn a_callback_on_another_host_gets_no_session() {
    let user = env("E2E_USER", "dev@company.nonpresent");

    for callback_host in [HOST_B, "unknown.example"] {
        let cb = sign_in(HOST_A, &user, callback_host).await;
        assert_no_session(
            &cb,
            &format!("login on {HOST_A}, callback on {callback_host}"),
        );
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        audit_log_contains("login_denied_host_binding", "callback_on_other_host"),
        "the other-host denial must emit its audit event"
    );
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn unknown_host_is_rejected_fail_closed_with_an_audit_event() {
    let auth_base = env("AUTH_BASE", "http://localhost:8087");
    let http = common::client();

    let denied = http
        .get(format!("{auth_base}/auth/login"))
        .header("Host", "unknown.example")
        .send()
        .await
        .unwrap();
    assert_eq!(
        denied.status(),
        403,
        "a Host matching no configured issuer must be rejected fail-closed"
    );
    let body: serde_json::Value = denied.json().await.unwrap();
    assert_eq!(body["status"], 403, "problem+json body expected: {body}");

    let log_path = env("AUTH3_LOG", "/tmp/authenticator-e2e-auth3.log");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let log = std::fs::read_to_string(&log_path)
        .unwrap_or_else(|e| panic!("read authenticator log {log_path}: {e}"));
    assert!(
        log.contains("login_denied_unknown_host"),
        "the unknown-host denial must emit its audit event (log: {log_path})"
    );
}

#[tokio::test]
#[ignore = "requires the run-e2e.sh stack (two realms + hosts-map authenticator)"]
async fn flat_single_issuer_config_matches_every_host() {
    let flat_base = env("AUTH_FLAT_BASE", "http://localhost:8083");
    let idp_a = env("E2E_IDP_ISSUER", "http://localhost:8084/realms/insight");
    let http = common::client();

    for host in ["whatever.example", "another.example:8443"] {
        let login = http
            .get(format!("{flat_base}/auth/login"))
            .header("Host", host)
            .send()
            .await
            .unwrap();
        assert_eq!(login.status(), 302, "flat config must serve Host {host}");
        assert!(
            location_of(&login).starts_with(idp_a.as_str()),
            "flat config always routes to its one issuer"
        );
    }
}
