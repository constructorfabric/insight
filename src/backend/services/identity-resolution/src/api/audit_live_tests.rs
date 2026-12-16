use std::error::Error;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use insight_audit::{Action, Emitter, Envelope, Outcome, Record, SubjectType};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tower::ServiceExt;
use uuid::Uuid;

use toolkit::api::OpenApiRegistryImpl;
use toolkit_security::SecurityContext;

use super::AppState;
use crate::config::GearConfig;
use crate::domain::resolution::EXCLUDED_PERSON;
use crate::infra::db::roles_repo::ADMIN_ROLE_ID;
use crate::infra::db::test_fixture::{FIXTURE_REASON, Fixture, SOURCE_TYPE, fixture_or_skip};

type R = Result<(), Box<dyn Error>>;

const VIEW_AS_ADMIN: &str = "admin-x";

struct Session {
    fixture: Fixture,
    operator: Uuid,
    view_as: bool,
}

#[derive(Clone)]
struct Caller {
    ctx: SecurityContext,
}

impl Session {
    async fn open(fixture: Fixture, view_as: bool) -> Result<Self, Box<dyn Error>> {
        let operator = fixture.person("operator@audit-live.test").await?;
        fixture.make_admin(operator).await?;
        Ok(Self {
            fixture,
            operator,
            view_as,
        })
    }

    fn app(&self, emitter: &Emitter) -> Result<Router, Box<dyn Error>> {
        let claims = if self.view_as {
            json!({"sub": self.operator, "act": {"sub": VIEW_AS_ADMIN}})
        } else {
            json!({"sub": self.operator})
        };
        let ctx = SecurityContext::builder()
            .subject_id(self.operator)
            .subject_type("user")
            .subject_tenant_id(self.fixture.tenant)
            .bearer_token(token(&claims))
            .build()?;
        let state = Arc::new(AppState {
            db: self.fixture.db.clone(),
            config: GearConfig::default(),
            audit: emitter.clone(),
        });
        let api = super::build_operations(Router::new(), &OpenApiRegistryImpl::new())
            .layer(from_fn_with_state(Caller { ctx }, inject))
            .layer(axum::Extension(state));
        Ok(api)
    }

    async fn call(
        &self,
        emitter: &Emitter,
        method: Method,
        uri: &str,
        body: Option<Value>,
    ) -> Result<(StatusCode, Value), Box<dyn Error>> {
        let builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("x-correlation-id", self.request_id());
        let request = match body {
            Some(body) => builder
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))?,
            None => builder.body(Body::empty())?,
        };
        let response = self.app(emitter)?.oneshot(request).await?;
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await?;
        Ok((
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    }

    fn request_id(&self) -> String {
        format!("corr-{}", self.fixture.tenant.simple())
    }

    fn account(&self, account_id: &str) -> Value {
        json!({"source": SOURCE_TYPE, "source_id": self.fixture.source_id, "id": account_id})
    }
}

async fn inject(
    axum::extract::State(caller): axum::extract::State<Caller>,
    mut req: Request<Body>,
    next: axum::middleware::Next,
) -> Response {
    req.extensions_mut().insert(caller.ctx);
    next.run(req).await
}

fn token(claims: &Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256"}"#);
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    format!("{header}.{payload}.signature")
}

async fn two_tenants() -> Result<Option<[Session; 2]>, Box<dyn Error>> {
    let Some(a) = fixture_or_skip().await? else {
        return Ok(None);
    };
    let b = a.in_another_tenant();
    Ok(Some([
        Session::open(a, true).await?,
        Session::open(b, false).await?,
    ]))
}

fn drain(mut rx: mpsc::Receiver<Record>) -> Vec<Record> {
    let mut records = Vec::new();
    while let Ok(record) = rx.try_recv() {
        records.push(record);
    }
    records
}

fn id_of(body: &Value, field: &str) -> Result<String, Box<dyn Error>> {
    Ok(body[field]
        .as_str()
        .ok_or_else(|| format!("no {field} in {body}"))?
        .to_owned())
}

struct Expected {
    action: Action,
    target_type: &'static str,
    target_id: String,
}

fn expect(action: Action, target_type: &'static str, target_id: &impl ToString) -> Expected {
    Expected {
        action,
        target_type,
        target_id: target_id.to_string(),
    }
}

fn assert_stream(
    records: &[Record],
    sessions: &[Session; 2],
    expected: &[Vec<Expected>; 2],
) -> Result<Vec<Envelope>, Box<dyn Error>> {
    let total: usize = expected.iter().map(Vec::len).sum();
    assert_eq!(records.len(), total, "one event per successful write");

    let mut envelopes = Vec::new();
    let mut records = records.iter();
    for (session, wanted) in sessions.iter().zip(expected) {
        let tenant = session.fixture.tenant;
        for want in wanted {
            let record = records.next().ok_or("an event is missing")?;
            let event = record.envelope()?;
            let case = format!("{:?} of tenant {tenant}", want.action);

            assert_eq!(record.key, tenant.to_string(), "message key: {case}");
            assert_eq!(event.tenant_id.as_uuid(), tenant, "tenant: {case}");
            assert_eq!(event.service, "identity-resolution", "{case}");
            assert_eq!(event.action, want.action, "{case}");
            assert_eq!(event.outcome, Outcome::Success, "{case}");
            assert_eq!(event.target.target_type, want.target_type, "{case}");
            assert_eq!(event.target.id, want.target_id, "{case}");
            assert_eq!(event.actor.subject_type, SubjectType::Person, "{case}");
            assert_eq!(event.actor.id, session.operator.to_string(), "{case}");
            assert_eq!(event.request_id, session.request_id(), "{case}");
            assert_eq!(
                event.impersonator.as_ref().map(|i| i.person_id.as_str()),
                session.view_as.then_some(VIEW_AS_ADMIN),
                "impersonator: {case}"
            );
            envelopes.push(event);
        }
    }
    Ok(envelopes)
}

#[tokio::test]
async fn a_role_write_is_audited_once_in_the_tenant_of_the_caller() -> R {
    let Some(sessions) = two_tenants().await? else {
        return Ok(());
    };
    let (emitter, rx) = Emitter::recording("identity-resolution");

    let mut expected = [Vec::new(), Vec::new()];
    for (session, wanted) in sessions.iter().zip(&mut expected) {
        let name = format!("auditor-{}", Uuid::now_v7().simple());
        let (status, body) = session
            .call(
                &emitter,
                Method::POST,
                "/v1/roles",
                Some(json!({"name": name})),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let role_id = id_of(&body, "role_id")?;

        let (status, body) = session
            .call(
                &emitter,
                Method::DELETE,
                &format!("/v1/roles/{role_id}"),
                None,
            )
            .await?;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

        wanted.push(expect(Action::RoleCreated, "role", &role_id));
        wanted.push(expect(Action::RoleDeleted, "role", &role_id));
    }
    drop(emitter);

    let events = assert_stream(&drain(rx), &sessions, &expected)?;
    assert!(
        events.iter().all(|e| e.details["name"]
            .as_str()
            .is_some_and(|n| n.starts_with("auditor-"))),
        "the role name is in the details"
    );
    Ok(())
}

#[tokio::test]
async fn a_role_assignment_write_is_audited_once_in_the_tenant_of_the_caller() -> R {
    let Some(sessions) = two_tenants().await? else {
        return Ok(());
    };
    let (emitter, rx) = Emitter::recording("identity-resolution");

    let mut expected = [Vec::new(), Vec::new()];
    for (session, wanted) in sessions.iter().zip(&mut expected) {
        let grantee = session.fixture.person("grantee@audit-live.test").await?;
        let (status, body) = session
            .call(
                &emitter,
                Method::POST,
                "/v1/person-roles",
                Some(json!({"person_id": grantee, "role_id": ADMIN_ROLE_ID})),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let grant = id_of(&body, "person_role_id")?;

        let (status, body) = session
            .call(
                &emitter,
                Method::DELETE,
                &format!("/v1/person-roles/{grant}"),
                None,
            )
            .await?;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

        wanted.push(expect(Action::PersonRoleCreated, "person_role", &grant));
        wanted.push(expect(Action::PersonRoleDeleted, "person_role", &grant));
    }
    drop(emitter);

    let events = assert_stream(&drain(rx), &sessions, &expected)?;
    for event in &events {
        assert_eq!(event.details["role_id"], json!(ADMIN_ROLE_ID), "{event:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_visibility_write_is_audited_once_in_the_tenant_of_the_caller() -> R {
    let Some(sessions) = two_tenants().await? else {
        return Ok(());
    };
    let (emitter, rx) = Emitter::recording("identity-resolution");

    let mut expected = [Vec::new(), Vec::new()];
    for (session, wanted) in sessions.iter().zip(&mut expected) {
        let viewer = session.fixture.person("viewer@audit-live.test").await?;
        let (status, body) = session
            .call(
                &emitter,
                Method::POST,
                "/v1/visibility",
                Some(json!({"viewer_person_id": viewer})),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let grant = id_of(&body, "visibility_id")?;

        let uri = format!("/v1/visibility/{grant}");
        let (status, body) = session.call(&emitter, Method::DELETE, &uri, None).await?;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        let (again, _) = session.call(&emitter, Method::DELETE, &uri, None).await?;
        assert_eq!(
            again,
            StatusCode::NO_CONTENT,
            "a second revoke stays idempotent"
        );

        wanted.push(expect(Action::VisibilityCreated, "visibility", &grant));
        wanted.push(expect(Action::VisibilityDeleted, "visibility", &grant));
    }
    drop(emitter);

    assert_stream(&drain(rx), &sessions, &expected)?;
    Ok(())
}

#[tokio::test]
async fn each_identity_correction_is_audited_once_in_the_tenant_of_the_caller() -> R {
    let Some(sessions) = two_tenants().await? else {
        return Ok(());
    };
    let (emitter, rx) = Emitter::recording("identity-resolution");

    let mut expected = [Vec::new(), Vec::new()];
    for (session, wanted) in sessions.iter().zip(&mut expected) {
        let f = &session.fixture;
        let unique = Uuid::now_v7().simple().to_string();
        let holder = f.person("holder@audit-live.test").await?;
        let other = f.person("other@audit-live.test").await?;
        let [bind, merge, detach, exclude] =
            ["bind", "merge", "detach", "exclude"].map(|verb| format!("acct-{verb}-{unique}"));
        for account in [&bind, &merge, &detach, &exclude] {
            f.bound_at(account, holder, FIXTURE_REASON, 60).await?;
        }

        let (status, body) = session
            .call(
                &emitter,
                Method::POST,
                "/v1/resolution/bind",
                Some(
                    json!({"bindings": [{"account": session.account(&bind), "person_id": other}]}),
                ),
            )
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        wanted.push(expect(Action::IdentityBound, "person", &other));

        let (status, body) = session
            .call(
                &emitter,
                Method::POST,
                "/v1/resolution/merge",
                Some(json!({"source_person_id": holder, "target_person_id": other})),
            )
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        wanted.push(expect(Action::IdentityMerged, "person", &other));

        let (status, body) = session
            .call(
                &emitter,
                Method::POST,
                "/v1/resolution/detach",
                Some(json!({"account": session.account(&detach)})),
            )
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        wanted.push(expect(
            Action::IdentityDetached,
            "person",
            &id_of(&body, "new_person_id")?,
        ));

        let (status, body) = session
            .call(
                &emitter,
                Method::POST,
                "/v1/resolution/exclude",
                Some(json!({"account": session.account(&exclude)})),
            )
            .await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        wanted.push(expect(Action::IdentityExcluded, "person", &EXCLUDED_PERSON));
    }
    drop(emitter);

    let events = assert_stream(&drain(rx), &sessions, &expected)?;
    for event in &events {
        let details = &event.details;
        assert!(
            details["applied"].as_u64().is_some_and(|n| n >= 1),
            "{details}"
        );
        assert_eq!(details["refused"], 0, "{details}");
        assert!(details["operation_id"].as_str().is_some(), "{details}");
        assert_eq!(event.outcome, Outcome::Success, "{details}");
        let accounts = details["accounts"].as_array().ok_or("no accounts")?;
        assert!(!accounts.is_empty(), "{details}");
        assert!(
            accounts.iter().all(|a| a["account_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("acct-"))),
            "every account key is named: {details}"
        );
        assert_eq!(
            details.get("source_person_id").is_some(),
            event.action == Action::IdentityMerged,
            "only a merge names its source person: {details}"
        );
        assert!(
            !details.to_string().contains('@'),
            "no address in {details}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_refused_admin_write_is_not_audited() -> R {
    let Some(sessions) = two_tenants().await? else {
        return Ok(());
    };
    let (emitter, rx) = Emitter::recording("identity-resolution");

    for session in &sessions {
        let outsider = Session {
            fixture: session.fixture.in_another_source_instance(),
            operator: session.fixture.person("outsider@audit-live.test").await?,
            view_as: session.view_as,
        };
        for (who, method, uri, body) in [
            (
                &outsider,
                Method::POST,
                "/v1/roles".to_owned(),
                Some(json!({"name": "denied"})),
            ),
            (
                session,
                Method::POST,
                "/v1/roles".to_owned(),
                Some(json!({"name": ""})),
            ),
            (
                session,
                Method::DELETE,
                format!("/v1/roles/{}", Uuid::now_v7()),
                None,
            ),
            (
                session,
                Method::DELETE,
                format!("/v1/person-roles/{}", Uuid::now_v7()),
                None,
            ),
            (
                session,
                Method::DELETE,
                format!("/v1/visibility/{}", Uuid::now_v7()),
                None,
            ),
            (
                session,
                Method::POST,
                "/v1/resolution/merge".to_owned(),
                Some(
                    json!({"source_person_id": Uuid::now_v7(), "target_person_id": Uuid::now_v7()}),
                ),
            ),
        ] {
            let (status, answer) = who.call(&emitter, method.clone(), &uri, body).await?;
            assert!(
                status.is_client_error(),
                "should refuse {method} {uri}: {status} {answer}"
            );
        }
    }
    drop(emitter);

    assert!(drain(rx).is_empty(), "a refused write must emit nothing");
    Ok(())
}
