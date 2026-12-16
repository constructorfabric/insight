use std::error::Error;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::header::AUTHORIZATION;
use axum::http::{Request, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use chrono::DateTime;
use insight_audit::{Action, Emitter};
use sea_orm::DatabaseConnection;
use serde_json::{Value, json};
use toolkit::api::OpenApiRegistryImpl;
use toolkit_security::SecurityContext;
use tower::ServiceExt as _;
use uuid::Uuid;

use super::{MAX_LIFETIME_DAYS, Owner, store};
use crate::api::AppState;
use crate::config::AuthenticatorConfig;
use crate::gear::AUDIT_SERVICE;
use crate::migration::api_token_schema;

const REDIS_VAR: &str = "INTEGRATION_TESTS_REDIS_URL";
const TOKENS: &str = "/v1/api-tokens";

pub(crate) const ADMIN: Uuid = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0001);
const OTHER_ADMIN: Uuid = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0002);
const CALLER_AUTHORIZATION: &str = "Bearer synthetic-caller-jwt";

pub(crate) type R = Result<(), Box<dyn Error>>;

fn gears_max_top() -> u64 {
    u64::try_from(toolkit_odata::ODataLimits::default().max_top).unwrap_or(u64::MAX)
}

pub(crate) struct Env {
    pub(crate) db: DatabaseConnection,
    pub(crate) redis_url: String,
}

pub(crate) async fn env_or_skip() -> Option<Env> {
    let Ok(redis_url) = std::env::var(REDIS_VAR) else {
        eprintln!("skipping: {REDIS_VAR} not set");
        return None;
    };
    let db = super::live_tests::connect_or_skip().await?;
    Some(Env { db, redis_url })
}

struct StubState {
    roles_status: StatusCode,
    roles: Vec<String>,
}

#[derive(Clone, Copy)]
pub(crate) struct StubSpec<'a> {
    pub(crate) roles: &'a [&'a str],
    pub(crate) roles_status: StatusCode,
}

impl Default for StubSpec<'_> {
    fn default() -> Self {
        Self {
            roles: &["admin"],
            roles_status: StatusCode::OK,
        }
    }
}

pub(crate) async fn spawn_identity(spec: StubSpec<'_>) -> Result<String, Box<dyn Error>> {
    let state = Arc::new(StubState {
        roles_status: spec.roles_status,
        roles: spec.roles.iter().map(|role| (*role).to_owned()).collect(),
    });

    let router = Router::new()
        .route(
            "/internal/persons/active-roles",
            get(|State(state): State<Arc<StubState>>| async move {
                (state.roles_status, Json(json!({"roles": state.roles})))
            }),
        )
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok(url)
}

async fn inject_caller(
    State((tenant, caller)): State<(Uuid, Uuid)>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let Ok(context) = SecurityContext::builder()
        .subject_id(caller)
        .subject_type("user")
        .subject_tenant_id(tenant)
        .build()
    else {
        unreachable!("subject_id and subject_tenant_id are set")
    };
    request.extensions_mut().insert(context);
    next.run(request).await
}

pub(crate) async fn app(
    redis_url: &str,
    identity_url: &str,
    tokens_db: Option<DatabaseConnection>,
    tenant: Uuid,
    audit: Emitter,
) -> Result<Router, Box<dyn Error>> {
    app_for(redis_url, identity_url, tokens_db, (tenant, ADMIN), audit).await
}

pub(crate) async fn app_for(
    redis_url: &str,
    identity_url: &str,
    tokens_db: Option<DatabaseConnection>,
    caller: (Uuid, Uuid),
    audit: Emitter,
) -> Result<Router, Box<dyn Error>> {
    let cfg = AuthenticatorConfig::default();
    let state = AppState::for_test(redis_url, identity_url, cfg, audit, tokens_db).await?;
    let openapi = OpenApiRegistryImpl::new();
    Ok(crate::api::register_routes(Router::new(), &openapi, state)
        .layer(from_fn_with_state(caller, inject_caller)))
}

pub(crate) fn request(
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> Result<Request<Body>, axum::http::Error> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(AUTHORIZATION, CALLER_AUTHORIZATION);
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => builder.body(Body::empty()),
    }
}

pub(crate) async fn body_json(response: Response) -> Result<Value, Box<dyn Error>> {
    let bytes = to_bytes(response.into_body(), 256 * 1024).await?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned())))
}

pub(crate) fn create_body(label: &str) -> Value {
    json!({"label": label, "lifetime_days": 30, "scopes": ["v3:api", "v3:mcp"]})
}

fn lifetime_body(days: i64) -> Value {
    json!({"label": "laptop", "lifetime_days": days, "scopes": ["v3:api"]})
}

fn revoke_body(reason: &str) -> Value {
    json!({"reason": reason})
}

fn str_of<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

async fn answer(app: &Router, request: Request<Body>) -> Result<Response, Box<dyn Error>> {
    Ok(app.clone().oneshot(request).await?)
}

async fn answer_json(
    app: &Router,
    request: Request<Body>,
) -> Result<(StatusCode, Value), Box<dyn Error>> {
    let response = answer(app, request).await?;
    let status = response.status();
    Ok((status, body_json(response).await?))
}

async fn stored_for(db: &DatabaseConnection, tenant: Uuid) -> Result<usize, Box<dyn Error>> {
    let page = store::Page {
        after: None,
        limit: gears_max_top(),
    };
    let owner = Owner {
        tenant_id: tenant,
        person_id: ADMIN,
    };
    Ok(store::list(db, owner, page).await?.0.len())
}

#[tokio::test]
#[ignore = "requires MariaDB and Redis; set INTEGRATION_TESTS_MARIADB_URL and INTEGRATION_TESTS_REDIS_URL"]
async fn a_refused_request_stores_no_token() -> R {
    let Some(env) = env_or_skip().await else {
        return Ok(());
    };
    let admin = StubSpec::default();
    let member = StubSpec {
        roles: &["member"],
        ..admin
    };
    let roles_down = StubSpec {
        roles_status: StatusCode::SERVICE_UNAVAILABLE,
        ..admin
    };
    let one = format!("{TOKENS}/{}", Uuid::now_v7());
    let revoke_uri = format!("{one}/revoke");
    let list = || request("GET", TOKENS, None);
    let query = |options: &str| request("GET", &format!("{TOKENS}?{options}"), None);
    let over_top = format!("$top={}", gears_max_top() + 1);
    let get = || request("GET", &one, None);
    let post = |body: &Value| request("POST", TOKENS, Some(body));
    let revoke = || request("POST", &revoke_uri, Some(&revoke_body("superseded")));
    let laptop = create_body("laptop");
    let blank = create_body("   ");
    let long = create_body(&"x".repeat(api_token_schema::LABEL_CHARS + 1));
    let no_days = lifetime_body(0);
    let over_max = lifetime_body(MAX_LIFETIME_DAYS + 1);
    let without_days = json!({"label": "laptop", "scopes": ["v3:api"]});
    let without_scopes = json!({"label": "laptop", "lifetime_days": 30});
    let no_scopes = json!({"label": "laptop", "lifetime_days": 30, "scopes": []});
    let unknown_scope =
        json!({"label": "laptop", "lifetime_days": 30, "scopes": ["v3:api", "admin"]});
    let with_person = json!({
        "label": "laptop",
        "lifetime_days": 30,
        "scopes": ["v3:api"],
        "person_id": OTHER_ADMIN.to_string()
    });
    let (forbidden, invalid) = (StatusCode::FORBIDDEN, StatusCode::BAD_REQUEST);
    let unprocessable = StatusCode::UNPROCESSABLE_ENTITY;
    let (label, days) = (Some("label"), Some("lifetime_days"));
    let scopes = Some("scopes");

    let cases = [
        (member, list()?, forbidden, None),
        (member, get()?, forbidden, None),
        (member, post(&laptop)?, forbidden, None),
        (member, revoke()?, forbidden, None),
        (roles_down, post(&laptop)?, forbidden, None),
        (admin, post(&blank)?, invalid, label),
        (admin, post(&long)?, invalid, label),
        (admin, post(&no_days)?, invalid, days),
        (admin, post(&over_max)?, invalid, days),
        (admin, post(&without_days)?, unprocessable, None),
        (admin, post(&without_scopes)?, unprocessable, None),
        (admin, post(&no_scopes)?, invalid, scopes),
        (admin, post(&unknown_scope)?, invalid, scopes),
        (admin, post(&with_person)?, unprocessable, None),
        (admin, query("cursor=%21%21")?, invalid, Some("cursor")),
        (admin, query("limit=0")?, invalid, Some("limit")),
        (admin, query(&over_top)?, invalid, Some("limit")),
        (admin, query("$skiptoken=%21%21")?, invalid, Some("cursor")),
        (
            admin,
            query("$filter=label%20eq%20%27x%27")?,
            invalid,
            Some("$filter"),
        ),
    ];

    for (case, (spec, request, status, field)) in cases.into_iter().enumerate() {
        let identity = spawn_identity(spec).await?;
        let tenant = Uuid::now_v7();
        let app = app(
            &env.redis_url,
            &identity,
            Some(env.db.clone()),
            tenant,
            Emitter::disabled(AUDIT_SERVICE),
        )
        .await?;
        let route = format!("{} {}", request.method(), request.uri());

        let response = answer(&app, request).await?;

        assert_eq!(response.status(), status, "case {case}: {route}");
        let refusal = body_json(response).await?.to_string();
        if let Some(field) = field {
            assert!(refusal.contains(field), "case {case}: {refusal}");
        }
        assert_eq!(stored_for(&env.db, tenant).await?, 0, "case {case}");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires MariaDB and Redis; set INTEGRATION_TESTS_MARIADB_URL and INTEGRATION_TESTS_REDIS_URL"]
async fn an_admin_creates_lists_and_reads_an_own_token() -> R {
    let Some(env) = env_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity(StubSpec::default()).await?;
    let tenant = Uuid::now_v7();
    let (audit, mut events) = Emitter::recording(AUDIT_SERVICE);
    let app = app(
        &env.redis_url,
        &identity,
        Some(env.db.clone()),
        tenant,
        audit,
    )
    .await?;

    let (status, created) = answer_json(
        &app,
        request("POST", TOKENS, Some(&create_body("  laptop  ")))?,
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    let token = str_of(&created, "token").to_owned();
    let token_id = str_of(&created, "token_id").to_owned();
    assert!(token.starts_with("iapi_v1_"), "created: {created}");
    assert_eq!(created["label"], json!("laptop"));
    assert_eq!(created["scopes"], json!(["v3:api", "v3:mcp"]));
    assert_eq!(
        created["hint"],
        json!(format!(
            "{}******{}",
            &token[..14],
            &token[token.len() - 4..]
        ))
    );
    let lifetime = DateTime::parse_from_rfc3339(str_of(&created, "expires_at"))?
        - DateTime::parse_from_rfc3339(str_of(&created, "created_at"))?;
    assert_eq!(lifetime.num_days(), 30, "created: {created}");

    let holder = super::holder_of(&env.db, &token, chrono::Utc::now()).await?;
    assert_eq!(
        holder.map(|holder| (
            holder.token_id.to_string(),
            holder.person_id,
            holder.tenant_id
        )),
        Some((token_id.clone(), ADMIN, tenant)),
        "the shown token must be the one the exchange looks up"
    );

    let one = format!("{TOKENS}/{token_id}");
    let (_, listed) = answer_json(&app, request("GET", TOKENS, None)?).await?;
    let (_, read) = answer_json(&app, request("GET", &one, None)?).await?;
    assert_eq!(listed["items"], json!([read.clone()]), "listed: {listed}");
    assert_eq!(listed["page_info"]["next_cursor"], Value::Null);
    assert_eq!(listed["page_info"]["limit"], json!(gears_max_top()));
    assert_eq!(read["hint"], created["hint"]);
    assert_eq!(read["scopes"], created["scopes"]);
    assert!(
        !listed.to_string().contains(&token),
        "a list must never carry the token: {listed}"
    );
    assert!(
        !read.to_string().contains(&token),
        "a read must never carry the token: {read}"
    );

    let record = events.try_recv()?;
    let event = record.envelope()?;
    assert_eq!(
        (event.action, event.target.id),
        (Action::ApiTokenCreated, token_id)
    );
    assert_eq!(
        (record.key, event.tenant_id.as_uuid()),
        (tenant.to_string(), tenant),
        "the event carries the tenant of the caller"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires MariaDB and Redis; set INTEGRATION_TESTS_MARIADB_URL and INTEGRATION_TESTS_REDIS_URL"]
async fn a_revoked_token_is_deleted_at_once_and_frees_its_label() -> R {
    let Some(env) = env_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity(StubSpec::default()).await?;
    let tenant = Uuid::now_v7();
    let (audit, mut events) = Emitter::recording(AUDIT_SERVICE);
    let app = app(
        &env.redis_url,
        &identity,
        Some(env.db.clone()),
        tenant,
        audit,
    )
    .await?;
    let (_, created) =
        answer_json(&app, request("POST", TOKENS, Some(&create_body("laptop")))?).await?;
    let token = str_of(&created, "token").to_owned();
    let token_id = str_of(&created, "token_id").to_owned();
    let revoke_uri = format!("{TOKENS}/{token_id}/revoke");

    let (status, revoked) = answer_json(
        &app,
        request("POST", &revoke_uri, Some(&revoke_body("key_compromise")))?,
    )
    .await?;

    assert_eq!(status, StatusCode::NO_CONTENT, "revoked: {revoked}");
    let again = answer(
        &app,
        request("POST", &revoke_uri, Some(&revoke_body("superseded")))?,
    )
    .await?;
    assert_eq!(
        again.status(),
        StatusCode::NO_CONTENT,
        "a repeated revoke is not an error"
    );
    let holder = super::holder_of(&env.db, &token, chrono::Utc::now()).await?;
    assert!(
        holder.is_none(),
        "a revoked token must not pass the exchange"
    );
    assert_eq!(
        stored_for(&env.db, tenant).await?,
        0,
        "a revoked token leaves no row"
    );
    let read = answer(&app, request("GET", &format!("{TOKENS}/{token_id}"), None)?).await?;
    assert_eq!(read.status(), StatusCode::NOT_FOUND);
    let (status, _) =
        answer_json(&app, request("POST", TOKENS, Some(&create_body("laptop")))?).await?;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "a revoked token frees its label"
    );

    for action in [Action::ApiTokenCreated, Action::ApiTokenRevoked] {
        let record = events.try_recv()?;
        let event = record.envelope()?;
        assert_eq!((event.action, event.target.id), (action, token_id.clone()));
        assert_eq!(record.key, tenant.to_string());
        if action == Action::ApiTokenRevoked {
            assert_eq!(event.details, json!({"reason": "key_compromise"}));
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires MariaDB and Redis; set INTEGRATION_TESTS_MARIADB_URL and INTEGRATION_TESTS_REDIS_URL"]
async fn an_admin_never_sees_or_revokes_a_token_of_another_admin() -> R {
    let Some(env) = env_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity(StubSpec::default()).await?;
    let tenant = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    let owner = app(
        &env.redis_url,
        &identity,
        Some(env.db.clone()),
        tenant,
        Emitter::disabled(AUDIT_SERVICE),
    )
    .await?;
    let (_, created) = answer_json(
        &owner,
        request("POST", TOKENS, Some(&create_body("laptop")))?,
    )
    .await?;
    let one = format!("{TOKENS}/{}", str_of(&created, "token_id"));

    for caller in [(tenant, OTHER_ADMIN), (other_tenant, ADMIN)] {
        let stranger = app_for(
            &env.redis_url,
            &identity,
            Some(env.db.clone()),
            caller,
            Emitter::disabled(AUDIT_SERVICE),
        )
        .await?;

        let (_, listed) = answer_json(&stranger, request("GET", TOKENS, None)?).await?;
        let read = answer(&stranger, request("GET", &one, None)?).await?;
        let revoke = request(
            "POST",
            &format!("{one}/revoke"),
            Some(&revoke_body("superseded")),
        )?;
        let revoked = answer(&stranger, revoke).await?;

        assert_eq!(listed["items"], json!([]), "caller {caller:?}");
        assert_eq!(read.status(), StatusCode::NOT_FOUND, "caller {caller:?}");
        assert_eq!(
            revoked.status(),
            StatusCode::NO_CONTENT,
            "caller {caller:?}"
        );
    }
    let read = answer(&owner, request("GET", &one, None)?).await?;
    assert_eq!(read.status(), StatusCode::OK);
    Ok(())
}

#[tokio::test]
#[ignore = "requires MariaDB and Redis; set INTEGRATION_TESTS_MARIADB_URL and INTEGRATION_TESTS_REDIS_URL"]
async fn the_list_pages_newest_first_and_the_cursor_continues_it() -> R {
    let Some(env) = env_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity(StubSpec::default()).await?;
    let tenant = Uuid::now_v7();
    let app = app(
        &env.redis_url,
        &identity,
        Some(env.db.clone()),
        tenant,
        Emitter::disabled(AUDIT_SERVICE),
    )
    .await?;
    let mut created = Vec::new();
    for label in ["one", "two", "three"] {
        let (_, token) =
            answer_json(&app, request("POST", TOKENS, Some(&create_body(label)))?).await?;
        created.push(str_of(&token, "token_id").to_owned());
    }

    let mut seen = Vec::new();
    let mut uri = format!("{TOKENS}?$top=2");
    loop {
        let (_, page) = answer_json(&app, request("GET", &uri, None)?).await?;
        let items = page["items"].as_array().cloned().unwrap_or_default();
        assert!(items.len() <= 2, "page: {page}");
        assert_eq!(page["page_info"]["limit"], json!(2), "page: {page}");
        seen.extend(items.iter().map(|item| str_of(item, "token_id").to_owned()));
        let Some(cursor) = page["page_info"]["next_cursor"].as_str() else {
            break;
        };
        uri = format!("{TOKENS}?limit=2&$skiptoken={cursor}");
    }

    created.reverse();
    assert_eq!(seen, created);

    Ok(())
}
