//! A local token issuer: a JWKS endpoint on loopback and a key that signs MCP access tokens.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use p256::SecretKey;
use p256::elliptic_curve::Generate as _;
use p256::elliptic_curve::sec1::ToSec1Point as _;
use p256::pkcs8::{EncodePrivateKey as _, LineEnding};
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::resource::Resource;
use crate::verifier::TokenVerifier;

/// The tenant `Issuer::claims` names.
pub const TENANT: Uuid = Uuid::from_u128(0x0192_a1b2_0000_7000_8000_0000_0000_00a1);

#[derive(Debug)]
pub struct Issuer {
    pub origin: String,
    key: EncodingKey,
    server: JoinHandle<()>,
}

impl Issuer {
    /// # Panics
    ///
    /// The loopback JWKS server does not start.
    pub async fn start() -> Self {
        let secret = SecretKey::generate();

        let Ok(pem) = secret.to_pkcs8_pem(LineEnding::LF) else {
            panic!("a generated key encodes as PKCS#8 PEM");
        };
        let Ok(key) = EncodingKey::from_ec_pem(pem.as_bytes()) else {
            panic!("a PKCS#8 PEM is a usable EC signing key");
        };

        let point = secret.public_key().to_sec1_point(false);
        let (Some(x), Some(y)) = (point.x(), point.y()) else {
            panic!("an uncompressed SEC1 point carries both coordinates");
        };

        let jwks = json!({
            "keys": [{
                "kty": "EC",
                "crv": "P-256",
                "use": "sig",
                "alg": "ES256",
                "kid": "test-key",
                "x": B64.encode(x),
                "y": B64.encode(y),
            }]
        });

        let app = axum::Router::new().route(
            "/.well-known/jwks.json",
            axum::routing::get(move || {
                let jwks = jwks.clone();
                async move { axum::Json(jwks) }
            }),
        );

        let Ok(listener) = tokio::net::TcpListener::bind("127.0.0.1:0").await else {
            panic!("an ephemeral loopback port is bindable");
        };
        let Ok(address) = listener.local_addr() else {
            panic!("a bound listener has a local address");
        };
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Self {
            origin: format!("http://{address}"),
            key,
            server,
        }
    }

    /// # Panics
    ///
    /// Never: the loopback origin is an allowed public URL.
    #[must_use]
    pub fn verifier(&self) -> TokenVerifier {
        let Ok(verifier) = TokenVerifier::new(&self.origin, "", true) else {
            panic!("a loopback origin is an allowed public URL");
        };

        verifier
    }

    /// The claims of an administrator's token for `resource`, in `TENANT`.
    ///
    /// # Panics
    ///
    /// The clock is before the epoch.
    #[must_use]
    pub fn claims(&self, resource: Resource) -> Value {
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            panic!("the clock is after the epoch");
        };
        let now = now.as_secs();

        json!({
            "sub": "0192a1b2-0000-7000-8000-000000000001",
            "tenant_id": TENANT.to_string(),
            "roles": "user admin",
            "sub_type": "user",
            "sid": "test-session",
            "iss": self.origin,
            "aud": format!("{}{}", self.origin, resource.path),
            "scope": format!("openid {}", resource.scope),
            "iat": now,
            "exp": now + 600,
            "jti": "test-token",
        })
    }

    /// # Panics
    ///
    /// The claims do not encode.
    #[must_use]
    pub fn sign(&self, claims: &Value) -> String {
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some("test-key".to_owned());

        let Ok(token) = encode(&header, claims, &self.key) else {
            panic!("the claims encode against the signing key");
        };

        token
    }

    pub fn stop(self) {
        self.server.abort();
    }
}
