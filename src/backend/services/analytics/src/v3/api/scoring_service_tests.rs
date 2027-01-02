use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::post;
use axum::{Form, Json, Router};
use p256::SecretKey;
use p256::elliptic_curve::Generate as _;
use p256::pkcs8::{EncodePrivateKey as _, LineEnding};
use uuid::Uuid;

use super::ScoringService;
use crate::v3::domain::access::TenantId;

type R = Result<(), Box<dyn std::error::Error>>;

#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

#[derive(serde::Deserialize)]
struct TokenForm {
    tenant_id: String,
}

async fn token(State(asked): State<Asked>, Form(form): Form<TokenForm>) -> Json<serde_json::Value> {
    asked
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(form.tenant_id.clone());

    Json(
        serde_json::json!({ "access_token": format!("token-of-{}", form.tenant_id), "expires_in": 300 }),
    )
}

async fn authenticator(asked: Asked) -> Result<String, Box<dyn std::error::Error>> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let app = Router::new().route("/token", post(token)).with_state(asked);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok(format!("http://{address}/token"))
}

#[tokio::test]
async fn scoring_asks_for_the_token_of_the_tenant_it_scores() -> R {
    let asked = Asked::default();
    let endpoint = authenticator(asked.clone()).await?;
    let key = tempfile::NamedTempFile::new()?;
    std::fs::write(
        key.path(),
        SecretKey::generate()
            .to_pkcs8_pem(LineEnding::LF)?
            .as_bytes(),
    )?;
    let service = ScoringService::open("insight-v3", key.path(), &endpoint)?;
    let tenant_a = TenantId::TEST;
    let tenant_b = TenantId::new(Uuid::from_u128(0xb)).unwrap_or_else(|| panic!("not nil"));

    let for_a = service.bearer(tenant_a).await?;
    let for_b = service.bearer(tenant_b).await?;

    assert_eq!(
        *asked
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        [tenant_a.to_string(), tenant_b.to_string()]
    );
    assert_ne!(
        for_a.header_value(),
        for_b.header_value(),
        "each tenant has its own token"
    );
    Ok(())
}
