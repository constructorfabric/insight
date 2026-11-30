use std::collections::HashMap;
use std::error::Error;

use axum::Form;
use axum::extract::State;
use axum::http::StatusCode;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use p256::SecretKey;
use p256::elliptic_curve::Generate as _;
use p256::pkcs8::{EncodePrivateKey as _, EncodePublicKey as _, LineEnding};
use uuid::Uuid;

use super::{TokenRequest, now_secs, token_handler};
use crate::api::test_support::state;
use crate::config::{AuthenticatorConfig, ServiceRegistryEntry};

type R = Result<(), Box<dyn Error>>;

const AUD: &str = "http://authenticator:8093/internal/token";
const SERVICE: &str = "testclient";

fn assertion(private_pem: &str) -> Result<String, Box<dyn Error>> {
    let now = now_secs();
    let claims = serde_json::json!({
        "iss": SERVICE,
        "sub": SERVICE,
        "aud": AUD,
        "jti": Uuid::now_v7().to_string(),
        "iat": now,
        "exp": now + 30,
    });
    let key = EncodingKey::from_ec_pem(private_pem.as_bytes())?;
    Ok(encode(&Header::new(Algorithm::ES256), &claims, &key)?)
}

fn request(private_pem: &str, tenant_id: &str) -> Result<TokenRequest, Box<dyn Error>> {
    Ok(TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        client_assertion_type: Some(super::ASSERTION_TYPE.to_owned()),
        client_assertion: Some(assertion(private_pem)?),
        tenant_id: Some(tenant_id.to_owned()),
    })
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn service_cannot_mint_a_token_for_a_tenant_outside_its_allowlist() -> R {
    let secret = SecretKey::generate();
    let private_pem = secret.to_pkcs8_pem(LineEnding::LF)?.to_string();
    let public_pem = secret.public_key().to_public_key_pem(LineEnding::LF)?;
    let (allowed, other) = (Uuid::now_v7(), Uuid::now_v7());

    let mut cfg = AuthenticatorConfig::default();
    cfg.service_tokens.audience = AUD.to_owned();
    cfg.service_tokens.services = HashMap::from([(
        SERVICE.to_owned(),
        ServiceRegistryEntry {
            public_keys: vec![public_pem],
            roles: vec!["service".to_owned()],
            tenants: vec![allowed.to_string()],
            ..Default::default()
        },
    )]);
    let state = state(cfg).await?;

    for (tenant, expected) in [
        (other.to_string(), StatusCode::FORBIDDEN),
        (String::new(), StatusCode::BAD_REQUEST),
        ("tenant-a".to_owned(), StatusCode::BAD_REQUEST),
        (allowed.to_string(), StatusCode::OK),
    ] {
        let response =
            token_handler(State(state.clone()), Form(request(&private_pem, &tenant)?)).await;
        assert_eq!(response.status(), expected, "tenant {tenant:?}");
    }
    Ok(())
}
