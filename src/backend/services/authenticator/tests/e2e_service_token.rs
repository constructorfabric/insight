#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use authenticator_sdk::ServiceTokenClient;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
use serde::Deserialize;
use toolkit_security::SecurityContext;
use uuid::Uuid;

const ALLOWED_TENANT: Uuid = Uuid::from_u128(0x0000_0000_df51_5b42_9538_d2b5_6b7e_e953);
const OTHER_TENANT: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_000b);

fn ctx(tenant: Uuid) -> SecurityContext {
    SecurityContext::builder()
        .subject_id(Uuid::from_u128(1))
        .subject_tenant_id(tenant)
        .build()
        .unwrap()
}

fn env(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_owned())
}

fn auth_base() -> String {
    env("AUTH_BASE", "http://localhost:8083")
}

fn token_endpoint() -> String {
    env("TOKEN_ENDPOINT", "http://localhost:8093/internal/token")
}

fn testclient_key_path() -> String {
    std::env::var("SVC_KEY").expect("SVC_KEY must point at the generated testclient private key")
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}
#[derive(Deserialize)]
struct Jwk {
    x: String,
    y: String,
    #[serde(default)]
    kid: Option<String>,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    tenant_id: String,
    roles: String,
    sid: String,
    aud: String,
}

async fn verify_against_jwks(jwt: &str) -> Claims {
    let http = common::client();
    let jwks: Jwks = http
        .get(format!("{}/.well-known/jwks.json", auth_base()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let header = jsonwebtoken::decode_header(jwt).unwrap();
    assert_eq!(header.alg, Algorithm::ES256);
    let jwk = jwks
        .keys
        .iter()
        .find(|k| header.kid.is_none() || k.kid == header.kid)
        .expect("a JWKS key matching the token kid");
    let decoding = DecodingKey::from_ec_components(&jwk.x, &jwk.y).unwrap();
    let mut validation = Validation::new(Algorithm::ES256);
    validation.set_audience(&["internal-services"]);
    decode::<Claims>(jwt, &decoding, &validation)
        .expect("service JWT verifies against the JWKS")
        .claims
}

#[tokio::test]
#[ignore = "requires a running authenticator + Redis stack with the dev registry"]
async fn service_token_full_loop() {
    let endpoint = token_endpoint();
    let client =
        ServiceTokenClient::from_key_file("testclient", testclient_key_path(), &endpoint).unwrap();
    let tenant = ctx(ALLOWED_TENANT);

    let bearer = client
        .bearer(&tenant)
        .await
        .expect("bearer() should mint a tenant-scoped token");
    let jwt = bearer
        .strip_prefix("Bearer ")
        .expect("bearer() returns a Bearer value");
    let claims = verify_against_jwks(jwt).await;
    let expected_sub =
        uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, b"service:testclient").to_string();
    assert_eq!(claims.sub, expected_sub, "sub is the per-service UUIDv5");
    assert_eq!(claims.sid, "service:testclient", "sid is service:<name>");
    assert_eq!(claims.aud, "internal-services");
    assert!(
        claims.roles.split_whitespace().any(|r| r == "service"),
        "service role always present, got {:?}",
        claims.roles
    );
    assert_eq!(
        claims.tenant_id,
        ALLOWED_TENANT.to_string(),
        "the requested tenant is carried in the token"
    );

    let assertion = client.make_assertion().unwrap();
    client
        .post(&assertion, &tenant)
        .await
        .expect("first use of an assertion succeeds");
    assert!(
        client.post(&assertion, &tenant).await.is_err(),
        "a replayed assertion must be rejected"
    );

    let (wrong_priv, _) = generate_keypair();
    let impostor = ServiceTokenClient::from_key_pem("testclient", &wrong_priv, &endpoint).unwrap();
    let forged = impostor.make_assertion().unwrap();
    assert!(
        impostor.post(&forged, &tenant).await.is_err(),
        "an assertion signed with an unregistered key must be rejected"
    );

    let refused = client
        .fetch(&ctx(OTHER_TENANT))
        .await
        .expect_err("a tenant outside the service's allowlist must be refused");
    assert!(
        format!("{refused:?}").contains("403"),
        "refusal must be 403, got {refused:?}"
    );
}

fn generate_keypair() -> (String, String) {
    use p256::SecretKey;
    use p256::elliptic_curve::Generate as _;
    use p256::pkcs8::{EncodePrivateKey as _, EncodePublicKey as _, LineEnding};
    let secret = SecretKey::generate();
    let priv_pem = secret.to_pkcs8_pem(LineEnding::LF).unwrap().to_string();
    let pub_pem = secret
        .public_key()
        .to_public_key_pem(LineEnding::LF)
        .unwrap();
    (priv_pem, pub_pem)
}
