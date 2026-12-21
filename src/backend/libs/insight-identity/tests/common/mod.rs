#![allow(
    dead_code,
    reason = "each test binary uses a different part of the stub"
)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::Query;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use insight_identity::IdentityClient;
use serde_json::Value;
use uuid::Uuid;

pub type R = Result<(), Box<dyn std::error::Error>>;

#[derive(Debug, Clone)]
pub struct Call {
    pub method: Method,
    pub path: String,
    pub query: HashMap<String, String>,
    pub authorization: Option<String>,
    pub body: Value,
}

impl Call {
    pub fn param(&self, name: &str) -> Option<&str> {
        self.query.get(name).map(String::as_str)
    }

    pub fn person_ids(&self) -> Vec<Uuid> {
        self.body["person_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().and_then(|id| id.parse().ok()))
            .collect()
    }
}

pub type Calls = Arc<Mutex<Vec<Call>>>;

pub fn calls(seen: &Calls) -> Vec<Call> {
    seen.lock()
        .unwrap_or_else(|error| panic!("{error}"))
        .clone()
}

pub fn person(number: u128) -> Uuid {
    Uuid::from_u128(number)
}

pub async fn stub<F>(answer: F) -> (IdentityClient, Calls)
where
    F: Fn(&Call) -> (StatusCode, Value) + Clone + Send + Sync + 'static,
{
    stub_at(answer, "").await
}

pub async fn stub_at<F>(answer: F, suffix: &str) -> (IdentityClient, Calls)
where
    F: Fn(&Call) -> (StatusCode, Value) + Clone + Send + Sync + 'static,
{
    let seen: Calls = Arc::default();
    let record = Arc::clone(&seen);
    let app = axum::Router::new().fallback(
        move |method: Method,
              uri: Uri,
              Query(query): Query<HashMap<String, String>>,
              headers: HeaderMap,
              body: Bytes| {
            let record = Arc::clone(&record);
            let answer = answer.clone();
            async move {
                let call = Call {
                    method,
                    path: uri.path().to_owned(),
                    query,
                    authorization: headers
                        .get("authorization")
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned),
                    body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                };
                let (status, json) = answer(&call);
                record
                    .lock()
                    .unwrap_or_else(|error| panic!("{error}"))
                    .push(call);
                (status, axum::Json(json))
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|error| panic!("the stub binds: {error}"));
    let address = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("the stub has an address: {error}"));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let client = IdentityClient::new(&format!("http://{address}{suffix}"))
        .unwrap_or_else(|error| panic!("the client builds: {error}"));

    (client, seen)
}

pub fn fixed(
    status: StatusCode,
    body: Value,
) -> impl Fn(&Call) -> (StatusCode, Value) + Clone + Send + Sync + 'static {
    move |_: &Call| (status, body.clone())
}
