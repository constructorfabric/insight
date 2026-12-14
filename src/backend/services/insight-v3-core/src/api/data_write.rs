use authenticator_sdk::Bearer;
use axum::http::HeaderMap;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use toolkit_canonical_errors::CanonicalError;

use super::AppState;
use crate::domain::access::PersonId;
use crate::domain::data_write::may_write_data;

pub(crate) const DATA_WRITE_REQUIRED: &str = "a personal API token needs the v3:data-write scope";
pub(crate) const CLAIMS_UNREADABLE: &str = "the claims of the gateway token cannot be read";

#[derive(Debug, Deserialize)]
struct BearerClaims {
    sub_type: String,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Debug)]
pub(crate) struct AdmittedAdministrator {
    person: PersonId,
    bearer: Bearer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DataWrite {
    Granted,
    MissingScope,
    UnreadableClaims,
}

pub(crate) async fn admit_administrator(
    state: &AppState,
    headers: &HeaderMap,
    denied: fn() -> CanonicalError,
) -> Result<AdmittedAdministrator, CanonicalError> {
    let caller = super::require_admin(state, headers, denied).await?;
    let bearer = Bearer::forwarded(headers)?;

    Ok(AdmittedAdministrator {
        person: caller.person,
        bearer,
    })
}

pub(crate) fn require_data_write(
    admitted: &AdmittedAdministrator,
    refused: fn(&'static str) -> CanonicalError,
) -> Result<PersonId, CanonicalError> {
    match data_write(&admitted.bearer) {
        DataWrite::Granted => Ok(admitted.person),

        DataWrite::MissingScope => {
            tracing::warn!(
                "Data write refused: the personal API token does not hold the v3:data-write scope"
            );
            Err(refused(DATA_WRITE_REQUIRED))
        }

        DataWrite::UnreadableClaims => {
            tracing::warn!("Data write refused: the claims of the gateway token cannot be read");
            Err(refused(CLAIMS_UNREADABLE))
        }
    }
}

// SAFETY: reads the claims without the signature. Only `AdmittedAdministrator` holds the
// bearer, and it exists only after identity accepted that same bearer.
fn data_write(bearer: &Bearer) -> DataWrite {
    let Some(claims) = bearer_claims(bearer) else {
        return DataWrite::UnreadableClaims;
    };
    let scope = claims.scope.as_deref().unwrap_or_default();

    if may_write_data(&claims.sub_type, scope) {
        DataWrite::Granted
    } else {
        DataWrite::MissingScope
    }
}

fn bearer_claims(bearer: &Bearer) -> Option<BearerClaims> {
    let value = bearer.header_value().to_str().ok()?;
    let token = value.strip_prefix("Bearer ")?;
    let mut parts = token.split('.');
    let (Some(_), Some(payload), Some(_), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;

    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
pub(crate) fn synthetic_bearer(sub_type: &str, scope: Option<&str>) -> String {
    let claims = serde_json::json!({ "sub_type": sub_type, "scope": scope });
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());

    format!("Bearer e30.{payload}.c2lnbmF0dXJl")
}

#[cfg(test)]
mod tests;
