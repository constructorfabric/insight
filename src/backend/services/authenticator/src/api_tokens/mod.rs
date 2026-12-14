use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use secrecy::SecretString;
use toolkit_security::crypto::{CryptoError, constant_time_eq, rng};
use uuid::Uuid;

use crate::migration::api_token_schema;

pub(crate) mod api;
pub(crate) mod db;
pub(crate) mod entity;
pub(crate) mod exchange;
pub(crate) mod scope;
pub(crate) mod store;

#[cfg(test)]
pub(crate) mod exchange_tests;
#[cfg(test)]
pub(crate) mod http_tests;
#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod tests;

const TOKEN_PREFIX: &str = "iapi_";
const FORMAT_VERSION: &str = "v1_";
const SECRET_ENTROPY_BYTES: usize = 32;
const SECRET_CHARS: usize = 43;
const KEY_ID_CHARS: usize = 32;
const HINT_HEAD_CHARS: usize = 6;
const HINT_TAIL_CHARS: usize = 4;
const HINT_MASK: &str = "******";
const HASH_ROUNDS: u32 = if cfg!(test) { 1_000 } else { 100_000 };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TokenHash([u8; 32]);

impl TokenHash {
    pub(crate) fn derive(key_id: Uuid, token: &str) -> Self {
        let mut hash = [0_u8; 32];
        pbkdf2::pbkdf2_hmac::<sha2::Sha256>(
            token.as_bytes(),
            key_id.as_bytes(),
            HASH_ROUNDS,
            &mut hash,
        );
        Self(hash)
    }

    pub(crate) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub(crate) fn matches(&self, stored: &[u8]) -> bool {
        constant_time_eq(stored, &self.0)
    }
}

#[derive(Debug)]
pub(crate) struct MintedToken {
    pub(crate) token_id: Uuid,
    pub(crate) token: SecretString,
    pub(crate) hash: TokenHash,
    pub(crate) hint: String,
}

pub(crate) fn mint() -> Result<MintedToken, CryptoError> {
    let mut entropy = [0_u8; SECRET_ENTROPY_BYTES];
    rng::fill(&mut entropy)?;

    let token_id = Uuid::now_v7();
    let key_id = token_id.simple().to_string();
    let secret = URL_SAFE_NO_PAD.encode(entropy);
    let token = format!("{TOKEN_PREFIX}{FORMAT_VERSION}{key_id}.{secret}");
    let hint = hint_of(&key_id, &secret);
    let hash = TokenHash::derive(token_id, &token);

    Ok(MintedToken {
        token_id,
        token: SecretString::from(token),
        hash,
        hint,
    })
}

fn hint_of(key_id: &str, secret: &str) -> String {
    let head = &key_id[..HINT_HEAD_CHARS];
    let tail = &secret[secret.len() - HINT_TAIL_CHARS..];
    format!("{TOKEN_PREFIX}{FORMAT_VERSION}{head}{HINT_MASK}{tail}")
}

pub(crate) fn presented_key_id(token: &str) -> Option<Uuid> {
    let body = token
        .strip_prefix(TOKEN_PREFIX)?
        .strip_prefix(FORMAT_VERSION)?;
    let (key_id, secret) = body.split_once('.')?;

    let key_id_ok = key_id.len() == KEY_ID_CHARS
        && key_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let secret_ok = secret.len() == SECRET_CHARS
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !key_id_ok || !secret_ok {
        return None;
    }
    Uuid::try_parse(key_id).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TokenLabel(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum LabelRejected {
    #[error("label must not be empty")]
    Empty,
    #[error("label must be at most {} characters", api_token_schema::LABEL_CHARS)]
    TooLong,
    #[error("label must not contain control characters")]
    ControlCharacter,
}

impl TokenLabel {
    pub(crate) fn parse(raw: &str) -> Result<Self, LabelRejected> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(LabelRejected::Empty);
        }
        if trimmed.chars().count() > api_token_schema::LABEL_CHARS {
            return Err(LabelRejected::TooLong);
        }
        if trimmed.chars().any(char::is_control) {
            return Err(LabelRejected::ControlCharacter);
        }
        Ok(Self(trimmed.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

pub(crate) const MAX_LIFETIME_DAYS: i64 = 365;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TokenLifetime(i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("lifetime must be from 1 to {MAX_LIFETIME_DAYS} days")]
pub(crate) struct LifetimeRejected;

impl TokenLifetime {
    pub(crate) fn parse(days: i64) -> Result<Self, LifetimeRejected> {
        if !(1..=MAX_LIFETIME_DAYS).contains(&days) {
            return Err(LifetimeRejected);
        }
        Ok(Self(days))
    }

    pub(crate) fn expiry_from(self, at: DateTime<Utc>) -> DateTime<Utc> {
        at + Duration::days(self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TokenHolder {
    pub(crate) token_id: Uuid,
    pub(crate) tenant_id: Uuid,
    pub(crate) person_id: Uuid,
    pub(crate) label: TokenLabel,
    pub(crate) scopes: scope::TokenScopes,
    pub(crate) expires_at: DateTime<Utc>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RevokeReason {
    NoLongerNeeded,
    Superseded,
    KeyCompromise,
}

impl RevokeReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::NoLongerNeeded => "no_longer_needed",
            Self::Superseded => "superseded",
            Self::KeyCompromise => "key_compromise",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Owner {
    pub(crate) tenant_id: Uuid,
    pub(crate) person_id: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PageCursor {
    pub(crate) created_at: DateTime<Utc>,
    pub(crate) id: Uuid,
}

impl PageCursor {
    pub(crate) fn encode(self) -> String {
        URL_SAFE_NO_PAD.encode(format!(
            "{}:{}",
            self.created_at.timestamp_millis(),
            self.id
        ))
    }

    pub(crate) fn decode(raw: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD.decode(raw).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        let (millis, id) = text.split_once(':')?;
        Some(Self {
            created_at: DateTime::from_timestamp_millis(millis.parse().ok()?)?,
            id: Uuid::try_parse(id).ok()?,
        })
    }
}

#[cfg(test)]
pub(crate) async fn holder_of(
    db: &impl sea_orm::ConnectionTrait,
    token: &str,
    at: DateTime<Utc>,
) -> Result<Option<TokenHolder>, sea_orm::DbErr> {
    let Some(key_id) = presented_key_id(token) else {
        return Ok(None);
    };
    let stored = store::holder(db, key_id, at).await?;
    Ok(stored
        .filter(|stored| TokenHash::derive(key_id, token).matches(&stored.hash))
        .map(|stored| stored.holder))
}
