use std::sync::{Arc, Mutex};

use axum::http::HeaderMap;
use insight_v3_core::host::{AiCallError, AiModel as _};
use secrecy::SecretString;
use serde_json::{Value, json};
use uuid::Uuid;

use super::V3AiModel;
use crate::api::AppState;
use crate::config::{AiAssistConfig, GearConfig, TenantSettingsMap};

const TENANT_A: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_00a1);
const TENANT_B: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_00b2);
const STAND_KEY: &str = "sk-ant-stand-key-for-tests";
const MODEL: &str = "claude-test-model";

type Seen = Arc<Mutex<Vec<(String, Value)>>>;

async fn spawn_anthropic() -> (String, Seen) {
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&seen);
    let app = axum::Router::new().route(
        "/v1/messages",
        axum::routing::post(
            move |headers: HeaderMap, axum::Json(body): axum::Json<Value>| {
                let record = Arc::clone(&record);
                async move {
                    let key = headers
                        .get("x-api-key")
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or_default()
                        .to_owned();
                    record
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push((key, body));
                    axum::Json(json!({ "content": [{ "type": "text", "text": "ok" }] }))
                }
            },
        ),
    );
    (serve(app).await, seen)
}

async fn spawn_answering(status: u16, body: &'static str) -> String {
    let app = axum::Router::new().route(
        "/v1/messages",
        axum::routing::post(move || async move {
            let status = axum::http::StatusCode::from_u16(status)
                .unwrap_or_else(|error| panic!("the stand-in status is valid: {error}"));
            (
                status,
                [(axum::http::header::CONTENT_TYPE, "application/json")],
                body,
            )
        }),
    );
    serve(app).await
}

async fn serve(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|error| panic!("the Anthropic stand-in listens: {error}"));
    let port = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("the Anthropic stand-in has a port: {error}"))
        .port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://127.0.0.1:{port}")
}

fn model_of(api_base: &str, api_key: &str, slots: usize) -> V3AiModel {
    let mut config = GearConfig {
        ai_assist: AiAssistConfig {
            enabled: true,
            api_base: api_base.to_owned(),
            api_key: SecretString::from(api_key.to_owned()),
            model: MODEL.to_owned(),
            request_timeout_secs: 5,
            ..AiAssistConfig::default()
        },
        ..GearConfig::default()
    };
    config.tenant_settings = serde_json::from_value::<TenantSettingsMap>(json!({
        TENANT_A.to_string(): { "ai_assist": { "enabled": false } }
    }))
    .unwrap_or_else(|error| panic!("the tenant settings parse: {error}"));
    let Ok(anthropic) = crate::infra::anthropic::AnthropicClient::new(
        &config.ai_assist.api_base,
        std::time::Duration::from_secs(config.ai_assist.request_timeout_secs),
    ) else {
        unreachable!("a client with no proxy config builds")
    };
    let Ok(identity) = insight_identity::IdentityClient::new("http://127.0.0.1:1") else {
        unreachable!("the static identity url builds a client")
    };
    V3AiModel::new(Arc::new(AppState {
        db: sea_orm::DatabaseConnection::default(),
        ch: insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            "http://127.0.0.1:1",
            "analytics",
        )),
        identity,
        anthropic,
        ai_calls: Arc::new(tokio::sync::Semaphore::new(slots)),
        report_generations: Arc::new(tokio::sync::Semaphore::new(1)),
        report_artifacts: Arc::new(tokio::sync::Semaphore::new(1)),
        drilldown_queries: Arc::new(tokio::sync::Semaphore::new(1)),
        drilldown_exports: Arc::new(tokio::sync::Semaphore::new(1)),
        config,
        external_links: insight_external_sources::ExternalSourceRegistry::default(),
        audit: insight_audit::Emitter::disabled("analytics"),
    }))
}

fn chat_request() -> Value {
    json!({
        "max_tokens": 64,
        "system": "answer",
        "messages": [{ "role": "user", "content": "commits per day" }]
    })
}

#[tokio::test]
async fn a_tenant_with_ai_off_is_refused_and_another_tenant_gets_the_deployment_key() {
    let (base, seen) = spawn_anthropic().await;
    let model = model_of(&base, STAND_KEY, 1);

    let refused = model.messages(TENANT_A, chat_request()).await;
    let answered = model.messages(TENANT_B, chat_request()).await;

    assert!(matches!(refused, Err(AiCallError::Disabled)), "{refused:?}");
    assert!(answered.is_ok(), "{answered:?}");
    let calls = seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(calls.len(), 1, "only tenant B reaches the model: {calls:?}");
    let (key, body) = &calls[0];
    assert_eq!(key, STAND_KEY);
    assert_eq!(body["model"], MODEL, "the host sets the model: {body}");
    assert_eq!(body["messages"][0]["content"], "commits per day", "{body}");
}

#[tokio::test]
async fn a_deployment_without_a_key_does_not_call_the_model() {
    let (base, seen) = spawn_anthropic().await;
    let model = model_of(&base, "  ", 1);

    let refused = model.messages(TENANT_B, chat_request()).await;

    assert!(matches!(refused, Err(AiCallError::NoKey)), "{refused:?}");
    assert!(
        seen.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
}

#[tokio::test]
async fn a_call_with_every_slot_taken_is_refused() {
    let (base, seen) = spawn_anthropic().await;
    let model = model_of(&base, STAND_KEY, 0);

    let refused = model.messages(TENANT_B, chat_request()).await;

    assert!(matches!(refused, Err(AiCallError::Busy)), "{refused:?}");
    assert!(
        seen.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
}

#[tokio::test]
async fn each_upstream_refusal_reaches_the_chat_as_its_own_error() {
    let cases = [
        (401, "{}", "TokenRejected"),
        (429, "{}", "Unavailable"),
        (503, "{}", "Unavailable"),
        (
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"bad tools"}}"#,
            "Failed",
        ),
        (200, "not json", "Failed"),
    ];

    for (status, body, expected) in cases {
        let api_base = spawn_answering(status, body).await;
        let model = model_of(&api_base, STAND_KEY, 1);

        let answer = model.messages(TENANT_B, chat_request()).await;

        let got = answer.map(|_| ()).map_err(|error| format!("{error:?}"));
        assert_eq!(
            got,
            Err(expected.to_owned()),
            "status {status} with body {body} should map to its own error"
        );
    }
}

#[tokio::test]
async fn explain_reads_the_text_and_the_usage_of_the_answer() {
    let api_base = spawn_answering(
        200,
        r#"{"content":[{"type":"text","text":"an answer"}],"usage":{"input_tokens":12,"output_tokens":7}}"#,
    )
    .await;
    let model = model_of(&api_base, STAND_KEY, 1);
    let token = zeroize::Zeroizing::new(STAND_KEY.to_owned());

    let answer = model
        .state
        .anthropic
        .message(&token, MODEL, 64, "system", "user")
        .await
        .unwrap_or_else(|error| panic!("the stand-in answers: {error}"));

    assert_eq!(answer.text, "an answer");
    assert_eq!(answer.usage.input_tokens, 12);
    assert_eq!(answer.usage.output_tokens, 7);
    assert!(format!("{model:?}").starts_with("V3AiModel"));
}
