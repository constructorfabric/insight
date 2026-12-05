use std::sync::Arc;

use axum::extract::{Extension, Query};
use axum::response::IntoResponse;
use axum::{Json, Router};
use serde::Serialize;
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::AppState;
use super::canonical_json::CanonicalJson;
use super::error::ProfileError;
use super::gate::{require_service, require_tenant_service};
use crate::domain::login_bootstrap;
use crate::infra::db::{persons_repo, resolution_repo, roles_repo};
use crate::infra::identity_evidence;

pub(super) fn register_routes(router: Router) -> Router {
    router
        .route(
            "/internal/persons/by-external-id",
            axum::routing::get(login_by_external_id),
        )
        .route(
            "/internal/persons/by-roster-email",
            axum::routing::get(login_by_roster_email),
        )
        .route(
            "/internal/persons/by-email-override",
            axum::routing::get(view_as_by_email),
        )
        .route(
            "/internal/persons/provision",
            axum::routing::post(provision_at_login),
        )
        .route(
            "/internal/persons/active-roles",
            axum::routing::get(active_roles),
        )
}

#[derive(Debug, Serialize)]
struct InternalPersonResponse {
    value_type: String,
    value: String,
    insight_source_type: &'static str,
    insight_source_id: Uuid,
}

#[derive(Debug, serde::Deserialize)]
struct InternalByExternalIdQuery {
    source_type: String,
    external_id: String,
}

async fn login_by_external_id(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Query(query): Query<InternalByExternalIdQuery>,
) -> Result<impl IntoResponse, CanonicalError> {
    require_tenant_service(&ctx)?;

    let source_type = query.source_type.trim();
    let external_id = query.external_id.trim();
    if source_type.is_empty() {
        return Err(ProfileError::invalid_argument()
            .with_field_violation("source_type", "source_type must not be empty", "REQUIRED")
            .create());
    }
    if external_id.is_empty() {
        return Err(ProfileError::invalid_argument()
            .with_field_violation("external_id", "external_id must not be empty", "REQUIRED")
            .create());
    }

    let person_id = lookup_by_external_id(&state, &ctx, source_type, external_id)
        .await?
        .ok_or_else(|| {
            ProfileError::not_found(format!(
                "person with source_type '{source_type}' external_id '{external_id}' not found"
            ))
            .with_resource(external_id.to_owned())
            .create()
        })?;

    Ok(Json(person_response(external_id, person_id)))
}

#[derive(Debug, serde::Deserialize)]
struct InternalProvisionRequest {
    source_type: String,
    external_id: String,
    tenant_id: Uuid,
}

async fn provision_at_login(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    CanonicalJson(req): CanonicalJson<InternalProvisionRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    require_tenant_service(&ctx)?;

    let principal =
        login_bootstrap::parse_principal(&req.source_type, &req.external_id, req.tenant_id)
            .map_err(|refusal| refused(refusal, &req))?;
    let (source_type, external_id) = (principal.source_type, principal.external_id);
    let tenant = login_bootstrap::provisioning_tenant(
        &state.config.tenant_default_id,
        principal.asserted_tenant,
        &ctx,
    )
    .map_err(|refusal| refused(login_bootstrap::Refusal::Tenant(refusal), &req))?;

    if let Some(person_id) = lookup_by_external_id(&state, &ctx, source_type, external_id).await? {
        return Ok(Json(person_response(external_id, person_id)));
    }

    let evidence = super::resolution::evidence_client(&state);
    let observed = identity_evidence::observed_account(&evidence, &ctx, source_type, external_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "login bootstrap: connector evidence lookup failed");
            CanonicalError::internal("lookup failed").create()
        })?
        .ok_or_else(|| {
            ProfileError::not_found(format!(
                "no connector has observed source_type '{source_type}' external_id '{external_id}'"
            ))
            .with_resource(external_id.to_owned())
            .create()
        })?;

    let row = login_bootstrap::decide(principal, &observed, tenant, chrono::Utc::now().naive_utc())
        .map_err(|refusal| refused(refusal, &req))?;

    let minted = resolution_repo::append_binding_if_unbound(&state.db, &ctx, &row)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "login bootstrap: binding write failed");
            CanonicalError::internal("provisioning failed").create()
        })?;

    let person_id = lookup_by_external_id(&state, &ctx, source_type, external_id)
        .await?
        .ok_or_else(|| {
            tracing::warn!(
                target: "audit",
                event = "login_bootstrap_refused_decided_account",
                source_type,
                external_id,
                "the account is already decided as not-a-person; no login identity for it"
            );
            ProfileError::not_found(format!(
                "source_type '{source_type}' external_id '{external_id}' resolves to no person"
            ))
            .with_resource(external_id.to_owned())
            .create()
        })?;

    if minted {
        tracing::info!(
            target: "audit",
            event = "login_bootstrap_person_provisioned",
            source_type,
            external_id,
            person_id = %person_id,
            "minted a person for an authenticated principal the roster already lists"
        );
    }

    Ok(Json(person_response(external_id, person_id)))
}

fn refused(refusal: login_bootstrap::Refusal, req: &InternalProvisionRequest) -> CanonicalError {
    use login_bootstrap::{Refusal, TenantRefusal};

    let resource = req.external_id.trim().to_owned();
    match refusal {
        Refusal::Invalid { field, message } => ProfileError::invalid_argument()
            .with_field_violation(field, message, "INVALID")
            .create(),
        Refusal::Tenant(TenantRefusal::Unconfigured) => ProfileError::failed_precondition()
            .with_precondition_violation(
                "tenant",
                "provisioning needs the service's default tenant to be configured",
                "tenant_unconfigured",
            )
            .create(),
        Refusal::Tenant(TenantRefusal::Mismatch) => ProfileError::invalid_argument()
            .with_field_violation(
                "tenant_id",
                "tenant_id must be the tenant of this journal and of the caller's token",
                "TENANT_MISMATCH",
            )
            .create(),
        Refusal::Closed => ProfileError::not_found(format!("'{resource}' is closed at its source"))
            .with_resource(resource)
            .create(),
        Refusal::Addressed => ProfileError::not_found(format!(
            "'{resource}' carries an address; identity resolution links it, \
             so there is nothing to bootstrap"
        ))
        .with_resource(resource)
        .create(),
    }
}

async fn lookup_by_external_id(
    state: &AppState,
    ctx: &SecurityContext,
    source_type: &str,
    external_id: &str,
) -> Result<Option<Uuid>, CanonicalError> {
    persons_repo::resolve_login_person_id(&state.db, ctx, source_type, external_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "internal by-external-id lookup failed");
            CanonicalError::internal("lookup failed").create()
        })
}

fn person_response(external_id: &str, person_id: Uuid) -> InternalPersonResponse {
    InternalPersonResponse {
        value_type: "id".to_owned(),
        value: external_id.to_owned(),
        insight_source_type: "person",
        insight_source_id: person_id,
    }
}

#[derive(Debug, serde::Deserialize)]
struct InternalActiveRolesQuery {
    person_id: Uuid,
}

#[derive(Debug, Serialize)]
struct InternalActiveRolesResponse {
    person_id: Uuid,
    roles: Vec<String>,
}

async fn active_roles(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Query(query): Query<InternalActiveRolesQuery>,
) -> Result<impl IntoResponse, CanonicalError> {
    require_tenant_service(&ctx)?;

    if query.person_id.is_nil() {
        return Err(ProfileError::invalid_argument()
            .with_field_violation("person_id", "person_id must not be nil", "REQUIRED")
            .create());
    }

    let roles = roles_repo::active_roles_of_person(&state.db, &ctx, query.person_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "internal active-roles lookup failed");
            CanonicalError::internal("lookup failed").create()
        })?;

    Ok(Json(InternalActiveRolesResponse {
        person_id: query.person_id,
        roles: roles.into_iter().map(|role| role.name).collect(),
    }))
}

#[derive(Debug, serde::Deserialize)]
struct InternalByEmailOverrideQuery {
    email: String,
}

async fn view_as_by_email(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Query(query): Query<InternalByEmailOverrideQuery>,
) -> Result<impl IntoResponse, CanonicalError> {
    require_tenant_service(&ctx)?;

    let email = query.email.trim();
    if email.is_empty() {
        return Err(ProfileError::invalid_argument()
            .with_field_violation("email", "email must not be empty", "REQUIRED")
            .create());
    }

    let person_id = persons_repo::resolve_override_person_id_by_email(&state.db, &ctx, email)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "internal by-email-override lookup failed");
            CanonicalError::internal("lookup failed").create()
        })?
        .ok_or_else(|| {
            ProfileError::not_found(format!("person with email '{email}' not found"))
                .with_resource(email.to_owned())
                .create()
        })?;

    Ok(Json(InternalPersonResponse {
        value_type: "email".to_owned(),
        value: email.to_owned(),
        insight_source_type: "person",
        insight_source_id: person_id,
    }))
}

#[derive(Debug, serde::Deserialize)]
struct InternalByRosterEmailQuery {
    email: String,
}

async fn login_by_roster_email(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Query(query): Query<InternalByRosterEmailQuery>,
) -> Result<impl IntoResponse, CanonicalError> {
    require_service(&ctx)?;

    let asked = login_bootstrap::parse_roster_email(
        &query.email,
        &state.config.roster_source_type,
        ctx.subject_tenant_id(),
    )
    .map_err(refused_roster_email)?;

    let candidates = persons_repo::resolve_person_ids_by_roster_email(
        &state.db,
        &ctx,
        asked.source_type,
        asked.address,
    )
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "internal by-roster-email lookup failed");
        CanonicalError::internal("lookup failed").create()
    })?;

    let resolved = login_bootstrap::choose_roster_email_match(&candidates)
        .ok_or_else(|| no_person_states(&asked))?;
    audit_contested_roster_email(&asked, &resolved);

    Ok(Json(InternalPersonResponse {
        value_type: "email".to_owned(),
        value: asked.address.to_owned(),
        insight_source_type: "person",
        insight_source_id: resolved.person_id,
    }))
}

fn no_person_states(asked: &login_bootstrap::RosterEmail<'_>) -> CanonicalError {
    ProfileError::not_found(format!(
        "no person holding a live {} account states email '{}'",
        asked.source_type, asked.address
    ))
    .with_resource(asked.address.to_owned())
    .create()
}

pub(super) fn audit_contested_roster_email(
    asked: &login_bootstrap::RosterEmail<'_>,
    resolved: &login_bootstrap::RosterEmailMatch,
) {
    if resolved.candidates <= 1 {
        return;
    }
    tracing::warn!(
        target: "audit",
        event = "login_roster_email_ambiguous",
        tenant_id = %asked.tenant_id,
        source_type = %asked.source_type,
        candidates = resolved.candidates,
        resolved_person_id = %resolved.person_id,
        "several persons state this roster address; resolving to the newest observation"
    );
}

pub(super) fn refused_roster_email(refusal: login_bootstrap::RosterEmailRefusal) -> CanonicalError {
    use login_bootstrap::RosterEmailRefusal as R;
    match refusal {
        R::AddressMissing => {
            tracing::warn!(
                "by-roster-email called with an empty address — the caller resolved no email claim"
            );
            ProfileError::invalid_argument()
                .with_field_violation("email", "email must not be empty", "REQUIRED")
                .create()
        }
        R::RosterUnconfigured => {
            tracing::warn!(
                "by-roster-email called with no roster_source_type configured — refusing to \
                 match a login address against every source"
            );
            ProfileError::failed_precondition()
                .with_precondition_violation(
                    "roster_source_type",
                    "resolving a login by address needs the roster source to be configured",
                    "roster_source_type_unconfigured",
                )
                .create()
        }
        R::TenantUnresolved => {
            tracing::warn!(
                "by-roster-email called with no tenant on the caller's token — refusing to \
                 match a login address across tenants"
            );
            ProfileError::failed_precondition()
                .with_precondition_violation(
                    "tenant_id",
                    "resolving a login by address needs the caller's tenant",
                    "tenant_unresolved",
                )
                .create()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_person_response_wire_shape() -> anyhow::Result<()> {
        let body = InternalPersonResponse {
            value_type: "email".to_owned(),
            value: "a@b.com".to_owned(),
            insight_source_type: "person",
            insight_source_id: Uuid::from_u128(1),
        };
        let json = serde_json::to_value(&body)?;
        assert_eq!(json["value_type"], "email");
        assert_eq!(json["value"], "a@b.com");
        assert_eq!(json["insight_source_type"], "person");
        assert_eq!(
            json["insight_source_id"],
            "00000000-0000-0000-0000-000000000001"
        );
        Ok(())
    }

    #[test]
    fn internal_active_roles_wire_shape() -> anyhow::Result<()> {
        let body = InternalActiveRolesResponse {
            person_id: Uuid::from_u128(1),
            roles: vec!["admin".to_owned(), "auditor".to_owned()],
        };
        let json = serde_json::to_value(&body)?;
        assert_eq!(json["person_id"], "00000000-0000-0000-0000-000000000001");
        assert_eq!(json["roles"], serde_json::json!(["admin", "auditor"]));
        Ok(())
    }
}
