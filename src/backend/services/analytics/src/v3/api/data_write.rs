use toolkit_canonical_errors::CanonicalError;

use super::{AppState, Authenticated};
use crate::v3::domain::access::Caller;
use crate::v3::domain::data_write::may_write_data;

pub(crate) const DATA_WRITE_REQUIRED: &str = "a personal API token needs the v3:data-write scope";

#[derive(Debug)]
pub(crate) struct AdmittedAdministrator<'a> {
    caller: Caller,
    auth: &'a Authenticated,
}

pub(crate) async fn admit_administrator<'a>(
    state: &AppState,
    auth: &'a Authenticated,
    denied: fn() -> CanonicalError,
) -> Result<AdmittedAdministrator<'a>, CanonicalError> {
    let caller = super::require_admin(state, auth, denied).await?;

    Ok(AdmittedAdministrator { caller, auth })
}

pub(crate) fn require_data_write(
    admitted: &AdmittedAdministrator<'_>,
    refused: fn(&'static str) -> CanonicalError,
) -> Result<Caller, CanonicalError> {
    let ctx = admitted.auth.context();
    // SAFETY: the plugin does not require `sub_type`; a token without it is not trusted to write.
    let Some(subject_type) = ctx.subject_type() else {
        tracing::warn!("Data write refused: the token names no subject type");
        return Err(refused(DATA_WRITE_REQUIRED));
    };

    if may_write_data(subject_type, ctx.token_scopes()) {
        return Ok(admitted.caller);
    }

    tracing::warn!(
        "Data write refused: the personal API token does not hold the v3:data-write scope"
    );
    Err(refused(DATA_WRITE_REQUIRED))
}

#[cfg(test)]
mod tests;
