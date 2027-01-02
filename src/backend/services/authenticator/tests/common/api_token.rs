use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use sea_orm::{ConnectionTrait as _, Database, DbBackend, Statement};
use uuid::Uuid;

// INVARIANT: the release binary hashes with this many rounds (api_tokens::HASH_ROUNDS).
const HASH_ROUNDS: u32 = 100_000;

fn env(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_owned())
}

pub struct Token {
    pub person_id: Uuid,
    pub value: String,
}

pub async fn store_token(tenant_id: Uuid, expires_at: DateTime<Utc>) -> Token {
    store_scoped_token(tenant_id, expires_at, "sql:read").await
}

pub async fn store_scoped_token(tenant_id: Uuid, expires_at: DateTime<Utc>, scopes: &str) -> Token {
    let token_id = Uuid::now_v7();
    let person_id = Uuid::now_v7();
    let secret = URL_SAFE_NO_PAD.encode(Uuid::now_v7().as_bytes().repeat(2));
    let value = format!("iapi_v1_{}.{}", token_id.simple(), &secret[..43]);
    let mut hash = [0_u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(
        value.as_bytes(),
        token_id.as_bytes(),
        HASH_ROUNDS,
        &mut hash,
    );

    let db = Database::connect(env(
        "DATABASE_URL",
        "mysql://root@127.0.0.1:3399/authenticator",
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::MySql,
        "INSERT INTO api_tokens \
         (id, insight_tenant_id, token_hash, person_id, label, hint, scopes, created_by, created_at, expires_at) \
         VALUES (?, ?, ?, ?, 'e2e', 'iapi_v1_e2e', ?, ?, ?, ?)",
        [
            token_id.as_bytes().to_vec().into(),
            tenant_id.as_bytes().to_vec().into(),
            hash.to_vec().into(),
            person_id.as_bytes().to_vec().into(),
            scopes.into(),
            person_id.as_bytes().to_vec().into(),
            (Utc::now() - Duration::days(1)).into(),
            expires_at.into(),
        ],
    ))
    .await
    .unwrap();
    Token { person_id, value }
}

pub async fn active_token(tenant_id: Uuid) -> Token {
    store_token(tenant_id, Utc::now() + Duration::days(1)).await
}

pub async fn set_roles(person_id: Uuid, roles: &str) {
    let identity = env("IDENTITY_BASE", "http://localhost:8092");
    let resp = reqwest::Client::new()
        .post(format!(
            "{identity}/__test/roles?person_id={person_id}&roles={roles}"
        ))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success(), "the identity stub sets roles");
}
