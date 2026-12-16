use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use insight_audit::{Action, Emitter, Envelope, Record, SubjectType};
use insight_clickhouse::test_support::Capture;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use toolkit::api::OpenApiRegistryImpl;
use toolkit_security::SecurityContext;
use tower::ServiceExt;
use uuid::Uuid;

use super::{
    ADMIN_ROLE_ID, IdentityClient, SOME_OTHER_ROLE, TestResult, body_json, build_state_with_ch,
    connect_or_skip, relabelling_custom_metric, spawn_identity_me,
};
use crate::domain::metric_crud::{CustomMetric, WriteOutcome, create_custom_metric};

const IMPERSONATOR: &str = "admin-x";
const OBSERVATION_SQL: &str = "SELECT * FROM gold.example_observations";

#[derive(Clone)]
struct Caller {
    tenant: Uuid,
    person: Uuid,
    token: String,
}

impl Caller {
    fn new(claims: &Value) -> Self {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        Self {
            tenant: Uuid::now_v7(),
            person: Uuid::now_v7(),
            token: format!("{header}.{payload}.signature"),
        }
    }

    fn viewing_as() -> Self {
        Self::new(&json!({ "act": { "sub": IMPERSONATOR } }))
    }

    fn own_session() -> Self {
        Self::new(&json!({}))
    }

    fn request(
        &self,
        method: &str,
        uri: &str,
        body: &Value,
    ) -> Result<Request<Body>, axum::http::Error> {
        Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", self.token))
            .header("x-correlation-id", format!("corr-{}", self.tenant))
            .body(Body::from(body.to_string()))
    }
}

struct Harness {
    db: sea_orm::DatabaseConnection,
    identity: IdentityClient,
    ch: Capture,
    emitter: Emitter,
    records: mpsc::Receiver<Record>,
}

impl Harness {
    async fn admin() -> Result<Option<Self>, Box<dyn std::error::Error>> {
        Self::with_roles(&[ADMIN_ROLE_ID]).await
    }

    async fn with_roles(roles: &[Uuid]) -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let Some(db) = connect_or_skip().await else {
            return Ok(None);
        };
        let (emitter, records) = Emitter::recording("analytics");
        Ok(Some(Self {
            db,
            identity: spawn_identity_me(roles).await?,
            ch: Capture::start().await?,
            emitter,
            records,
        }))
    }

    fn app(&self, caller: &Caller) -> Router {
        let ch = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            self.ch.url(),
            "analytics",
        ));
        let mut state = build_state_with_ch(self.db.clone(), self.identity.clone(), ch);
        state.config.ai_assist.enabled = true;
        state.audit = self.emitter.clone();
        let openapi = OpenApiRegistryImpl::new();
        crate::api::register_routes(Router::new(), &openapi, Arc::new(state))
            .layer(from_fn_with_state(caller.clone(), inject_caller))
    }

    async fn send(
        &self,
        caller: &Caller,
        method: &str,
        uri: &str,
        body: &Value,
    ) -> Result<Response, Box<dyn std::error::Error>> {
        Ok(self
            .app(caller)
            .oneshot(caller.request(method, uri, body)?)
            .await?)
    }

    fn drain(&mut self) -> Result<Vec<(String, Envelope)>, Box<dyn std::error::Error>> {
        let mut out = Vec::new();
        while let Ok(record) = self.records.try_recv() {
            let envelope = record.envelope()?;
            out.push((record.key, envelope));
        }
        Ok(out)
    }
}

async fn inject_caller(
    axum::extract::State(caller): axum::extract::State<Caller>,
    mut req: Request<Body>,
    next: axum::middleware::Next,
) -> Response {
    let Ok(ctx) = SecurityContext::builder()
        .subject_id(caller.person)
        .subject_type("user")
        .subject_tenant_id(caller.tenant)
        .bearer_token(caller.token.clone())
        .build()
    else {
        unreachable!("subject_id + subject_tenant_id are set")
    };
    req.extensions_mut().insert(ctx);
    next.run(req).await
}

/// One write per tenant: `a` views as another person, `b` uses its own session.
struct Expected<'a> {
    action: Action,
    target_type: &'a str,
    target_a: &'a str,
    target_b: &'a str,
}

fn assert_one_event_per_tenant(
    events: &[(String, Envelope)],
    a: &Caller,
    b: &Caller,
    expected: &Expected<'_>,
) -> TestResult {
    for (key, event) in events {
        assert_eq!(
            key,
            &event.tenant_id.to_string(),
            "the message key is the event tenant"
        );
    }
    let stream = |caller: &Caller| -> Vec<&Envelope> {
        events
            .iter()
            .filter(|(key, _)| *key == caller.tenant.to_string())
            .map(|(_, event)| event)
            .collect()
    };
    let (stream_a, stream_b) = (stream(a), stream(b));
    assert_eq!(
        stream_a.len(),
        1,
        "tenant A gets exactly one event: {events:?}"
    );
    assert_eq!(
        stream_b.len(),
        1,
        "tenant B gets exactly one event: {events:?}"
    );
    assert_eq!(events.len(), 2, "no event outside the two tenants");

    for (caller, event, target, impersonator) in [
        (a, stream_a[0], expected.target_a, Some(IMPERSONATOR)),
        (b, stream_b[0], expected.target_b, None),
    ] {
        assert_eq!(event.tenant_id.as_uuid(), caller.tenant);
        assert_eq!(event.service, "analytics");
        assert_eq!(event.action, expected.action);
        assert_eq!(event.target.target_type, expected.target_type);
        assert_eq!(event.target.id, target);
        assert_eq!(event.actor.subject_type, SubjectType::Person);
        assert_eq!(event.actor.id, caller.person.to_string());
        assert_eq!(
            event.impersonator.as_ref().map(|i| i.person_id.as_str()),
            impersonator
        );
        assert_eq!(event.request_id, format!("corr-{}", caller.tenant));
    }
    let other_tenant = b.tenant.to_string();
    assert!(
        !serde_json::to_string(stream_a[0])?.contains(&other_tenant),
        "nothing of tenant B reaches tenant A's event"
    );
    Ok(())
}

fn metric(caller: &Caller) -> Value {
    let suffix = caller.tenant.simple();
    relabelling_custom_metric(
        &format!("custom.a{suffix}"),
        &format!("custom_a{suffix}"),
        OBSERVATION_SQL,
    )
}

fn metric_key(caller: &Caller) -> String {
    format!("custom.a{}", caller.tenant.simple())
}

async fn seed_metric(harness: &Harness, caller: &Caller) -> TestResult {
    let graph: CustomMetric = serde_json::from_value(metric(caller))?;
    let outcome = create_custom_metric(&harness.db, caller.tenant, &graph).await?;
    assert!(matches!(outcome, WriteOutcome::Created), "seed the metric");
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn a_created_metric_is_audited_in_its_own_tenant() -> TestResult {
    let Some(mut h) = Harness::admin().await? else {
        return Ok(());
    };
    let (a, b) = (Caller::viewing_as(), Caller::own_session());

    for caller in [&a, &b] {
        let resp = h
            .send(caller, "POST", "/v1/metrics", &metric(caller))
            .await?;
        assert_eq!(resp.status(), StatusCode::CREATED);
    }

    let events = h.drain()?;
    let (key_a, key_b) = (metric_key(&a), metric_key(&b));
    assert_one_event_per_tenant(
        &events,
        &a,
        &b,
        &Expected {
            action: Action::MetricCreated,
            target_type: "metric",
            target_a: &key_a,
            target_b: &key_b,
        },
    )
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn a_replaced_metric_is_audited_in_its_own_tenant() -> TestResult {
    let Some(mut h) = Harness::admin().await? else {
        return Ok(());
    };
    let (a, b) = (Caller::viewing_as(), Caller::own_session());

    for caller in [&a, &b] {
        seed_metric(&h, caller).await?;
        let mut changed = metric(caller);
        changed["label"] = json!("Relabelled");
        let uri = format!("/v1/metrics/{}", metric_key(caller));
        let resp = h.send(caller, "PUT", &uri, &changed).await?;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    let events = h.drain()?;
    let (key_a, key_b) = (metric_key(&a), metric_key(&b));
    assert_one_event_per_tenant(
        &events,
        &a,
        &b,
        &Expected {
            action: Action::MetricReplaced,
            target_type: "metric",
            target_a: &key_a,
            target_b: &key_b,
        },
    )
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn a_metric_import_is_audited_once_in_its_own_tenant() -> TestResult {
    let Some(mut h) = Harness::admin().await? else {
        return Ok(());
    };
    let (a, b) = (Caller::viewing_as(), Caller::own_session());

    seed_metric(&h, &a).await?;
    let suffix = a.tenant.simple();
    let fresh = relabelling_custom_metric(
        &format!("custom.n{suffix}"),
        &format!("custom_n{suffix}"),
        OBSERVATION_SQL,
    );
    let resp = h
        .send(
            &a,
            "POST",
            "/v1/metrics/import",
            &json!({ "metrics": [metric(&a), fresh] }),
        )
        .await?;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = h
        .send(
            &b,
            "POST",
            "/v1/metrics/import",
            &json!({ "metrics": [metric(&b)] }),
        )
        .await?;
    assert_eq!(resp.status(), StatusCode::OK);

    let events = h.drain()?;
    assert_one_event_per_tenant(
        &events,
        &a,
        &b,
        &Expected {
            action: Action::MetricsImported,
            target_type: "metric",
            target_a: "",
            target_b: "",
        },
    )?;
    let details = |caller: &Caller| {
        events
            .iter()
            .find(|(key, _)| *key == caller.tenant.to_string())
            .map(|(_, event)| event.details.clone())
    };
    assert_eq!(
        details(&a),
        Some(json!({
            "imported": 1,
            "skipped": 1,
            "metric_keys": [format!("custom.n{suffix}")],
            "metric_keys_truncated": false,
        })),
        "the event lists only the keys this import wrote"
    );
    assert_eq!(
        details(&b).map(|d| d["metric_keys"].clone()),
        Some(json!([metric_key(&b)]))
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn a_deleted_metric_is_audited_in_its_own_tenant() -> TestResult {
    let Some(mut h) = Harness::admin().await? else {
        return Ok(());
    };
    let (a, b) = (Caller::viewing_as(), Caller::own_session());

    for caller in [&a, &b] {
        seed_metric(&h, caller).await?;
        let uri = format!("/v1/metrics/{}", metric_key(caller));
        let resp = h.send(caller, "DELETE", &uri, &json!({})).await?;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }

    let events = h.drain()?;
    let (key_a, key_b) = (metric_key(&a), metric_key(&b));
    assert_one_event_per_tenant(
        &events,
        &a,
        &b,
        &Expected {
            action: Action::MetricDeleted,
            target_type: "metric",
            target_a: &key_a,
            target_b: &key_b,
        },
    )
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn saved_ai_settings_are_audited_in_their_own_tenant_without_the_prompt() -> TestResult {
    let Some(mut h) = Harness::admin().await? else {
        return Ok(());
    };
    let (a, b) = (Caller::viewing_as(), Caller::own_session());
    let prompt = "Explain the tile in two sentences.";

    for caller in [&a, &b] {
        let body = json!({ "system_prompt": prompt });
        let resp = h.send(caller, "PUT", "/v1/ai/settings", &body).await?;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    let events = h.drain()?;
    let (tenant_a, tenant_b) = (a.tenant.to_string(), b.tenant.to_string());
    assert_one_event_per_tenant(
        &events,
        &a,
        &b,
        &Expected {
            action: Action::AiSettingsSaved,
            target_type: "ai_settings",
            target_a: &tenant_a,
            target_b: &tenant_b,
        },
    )?;
    for (_, event) in &events {
        assert_eq!(
            event.details,
            json!({ "system_prompt_chars": prompt.chars().count() })
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn reset_ai_settings_are_audited_in_their_own_tenant() -> TestResult {
    let Some(mut h) = Harness::admin().await? else {
        return Ok(());
    };
    let (a, b) = (Caller::viewing_as(), Caller::own_session());

    for caller in [&a, &b] {
        let resp = h
            .send(caller, "DELETE", "/v1/ai/settings", &json!({}))
            .await?;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }

    let events = h.drain()?;
    let (tenant_a, tenant_b) = (a.tenant.to_string(), b.tenant.to_string());
    assert_one_event_per_tenant(
        &events,
        &a,
        &b,
        &Expected {
            action: Action::AiSettingsDeleted,
            target_type: "ai_settings",
            target_a: &tenant_a,
            target_b: &tenant_b,
        },
    )
}

const CONTEXT_TITLE: &str = "How the team plans";
const CONTEXT_BODY: &str = "Sprint planning is on Monday.";

async fn create_context(
    h: &Harness,
    caller: &Caller,
) -> Result<String, Box<dyn std::error::Error>> {
    create_context_in(h, caller, "tenant").await
}

async fn create_context_in(
    h: &Harness,
    caller: &Caller,
    scope: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    let body = json!({ "scope": scope, "title": CONTEXT_TITLE, "body": CONTEXT_BODY });
    let resp = h.send(caller, "POST", "/v1/ai/context", &body).await?;
    assert_eq!(resp.status(), StatusCode::CREATED);
    Ok(body_json(resp).await?["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

fn assert_no_context_text(events: &[(String, Envelope)]) {
    for (_, event) in events {
        let details = event.details.to_string();
        assert!(
            !details.contains(CONTEXT_TITLE) && !details.contains(CONTEXT_BODY),
            "context text must stay out of the event: {details}"
        );
    }
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn created_ai_context_is_audited_in_its_own_tenant_without_its_text() -> TestResult {
    let Some(mut h) = Harness::admin().await? else {
        return Ok(());
    };
    let (a, b) = (Caller::viewing_as(), Caller::own_session());

    let id_a = create_context(&h, &a).await?;
    let id_b = create_context(&h, &b).await?;

    let events = h.drain()?;
    assert_one_event_per_tenant(
        &events,
        &a,
        &b,
        &Expected {
            action: Action::AiContextCreated,
            target_type: "ai_context",
            target_a: &id_a,
            target_b: &id_b,
        },
    )?;
    assert_no_context_text(&events);
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn updated_ai_context_is_audited_in_its_own_tenant_without_its_text() -> TestResult {
    let Some(mut h) = Harness::admin().await? else {
        return Ok(());
    };
    let (a, b) = (Caller::viewing_as(), Caller::own_session());
    let id_a = create_context(&h, &a).await?;
    let id_b = create_context(&h, &b).await?;
    h.drain()?;

    for (caller, id) in [(&a, &id_a), (&b, &id_b)] {
        let body = json!({ "body": CONTEXT_BODY });
        let resp = h
            .send(caller, "PATCH", &format!("/v1/ai/context/{id}"), &body)
            .await?;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    let events = h.drain()?;
    assert_one_event_per_tenant(
        &events,
        &a,
        &b,
        &Expected {
            action: Action::AiContextUpdated,
            target_type: "ai_context",
            target_a: &id_a,
            target_b: &id_b,
        },
    )?;
    assert_no_context_text(&events);
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn deleted_ai_context_is_audited_in_its_own_tenant() -> TestResult {
    let Some(mut h) = Harness::admin().await? else {
        return Ok(());
    };
    let (a, b) = (Caller::viewing_as(), Caller::own_session());
    let id_a = create_context(&h, &a).await?;
    let id_b = create_context(&h, &b).await?;
    h.drain()?;

    for (caller, id) in [(&a, &id_a), (&b, &id_b)] {
        let resp = h
            .send(
                caller,
                "DELETE",
                &format!("/v1/ai/context/{id}"),
                &json!({}),
            )
            .await?;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }

    let events = h.drain()?;
    assert_one_event_per_tenant(
        &events,
        &a,
        &b,
        &Expected {
            action: Action::AiContextDeleted,
            target_type: "ai_context",
            target_a: &id_a,
            target_b: &id_b,
        },
    )
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn a_person_scope_context_entry_is_not_an_admin_event() -> TestResult {
    let Some(mut h) = Harness::admin().await? else {
        return Ok(());
    };
    let (a, b) = (Caller::viewing_as(), Caller::own_session());

    for caller in [&a, &b] {
        let id = create_context_in(&h, caller, "person").await?;
        let uri = format!("/v1/ai/context/{id}");
        let resp = h
            .send(caller, "PATCH", &uri, &json!({ "body": CONTEXT_BODY }))
            .await?;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = h.send(caller, "DELETE", &uri, &json!({})).await?;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }

    assert!(
        h.drain()?.is_empty(),
        "a person-scope entry emits no admin event"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn a_refused_or_failed_write_is_not_audited() -> TestResult {
    let Some(mut non_admin) = Harness::with_roles(&[SOME_OTHER_ROLE]).await? else {
        return Ok(());
    };
    let caller = Caller::own_session();
    for (method, uri, body) in [
        ("POST", "/v1/metrics", metric(&caller)),
        ("PUT", "/v1/ai/settings", json!({ "system_prompt": "ours" })),
        ("DELETE", "/v1/ai/settings", json!({})),
    ] {
        let resp = non_admin.send(&caller, method, uri, &body).await?;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{method} {uri}");
    }
    assert!(
        non_admin.drain()?.is_empty(),
        "a refused write emits nothing"
    );

    let Some(mut admin) = Harness::admin().await? else {
        return Ok(());
    };
    let other = Caller::own_session();
    let missing = format!("/v1/metrics/{}", metric_key(&other));
    let resp = admin.send(&other, "DELETE", &missing, &json!({})).await?;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let resp = admin
        .send(
            &other,
            "DELETE",
            &format!("/v1/ai/context/{}", Uuid::now_v7()),
            &json!({}),
        )
        .await?;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert!(admin.drain()?.is_empty(), "a failed write emits nothing");
    Ok(())
}
