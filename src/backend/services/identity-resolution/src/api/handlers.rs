use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::Json;
use axum::extract::Extension;
use axum::response::IntoResponse;
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::AppState;
use super::canonical_json::CanonicalJson;
use super::error::ProfileError;
use super::gate::require_caller;
use crate::domain::profile::{
    BatchProfilesRequest, ParentProjection, PersonResponse, ResolveProfileRequest, assemble_person,
    assemble_profile, latest_values,
};
use crate::domain::profile_batch::{self, BatchProfilesError};
use crate::infra::db::{persons_repo, subchart_repo};

pub async fn resolve_profile(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    CanonicalJson(req): CanonicalJson<ResolveProfileRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    let tenant = ctx.subject_tenant_id();
    let caller = require_caller(&ctx)?;
    let candidate_ids = resolve_person_ids(&state, &ctx, &req).await?;
    let visible = visible_person_ids(&state, &ctx, caller, candidate_ids).await?;
    let person_id = sole_visible_person(&visible, &req.value)?;

    let observations = persons_repo::fetch_person_observations(&state.db, &ctx, person_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "fetch person observations failed");
            CanonicalError::internal("profile assembly failed").create()
        })?;
    if observations.is_empty() {
        return Err(ProfileError::not_found("person not found")
            .with_resource(req.value.clone())
            .create());
    }
    let source_ids = persons_repo::current_source_ids_for_person(&state.db, &ctx, person_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "fetch source ids failed");
            CanonicalError::internal("profile assembly failed").create()
        })?;
    let parent = resolve_parent(&state, &ctx, person_id).await?;
    let subordinates = resolve_subordinates(&state, &ctx, person_id).await?;
    Ok(Json(assemble_profile(
        person_id,
        tenant,
        observations,
        source_ids,
        parent,
        subordinates,
    )))
}

struct VisibleCandidates(Vec<Uuid>);

fn sole_visible_person(visible: &VisibleCandidates, value: &str) -> Result<Uuid, CanonicalError> {
    match visible.0.as_slice() {
        [] => Err(ProfileError::not_found("person not found")
            .with_resource(value.to_owned())
            .create()),
        [person_id] => Ok(*person_id),
        ids => {
            let list = ids
                .iter()
                .map(Uuid::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            Err(ProfileError::aborted(format!(
                "identity resolves to {} persons: {list}",
                ids.len()
            ))
            .with_reason("AMBIGUOUS_PROFILE")
            .create())
        }
    }
}

pub async fn batch_profiles(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    CanonicalJson(req): CanonicalJson<BatchProfilesRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    let caller = require_caller(&ctx)?;

    let response = profile_batch::resolve_batch_profiles(
        &state.db,
        &ctx,
        caller,
        req,
        &state.config.org_chart_source_type,
        state.config.visibility_policy,
    )
    .await
    .map_err(batch_profile_read_error)?;

    Ok(Json(response))
}

#[expect(clippy::needless_pass_by_value, reason = "used directly as map_err")]
fn batch_profile_read_error(error: BatchProfilesError) -> CanonicalError {
    tracing::error!(%error, "batch profile read failed");
    CanonicalError::internal("profile assembly failed").create()
}

async fn visible_person_ids(
    state: &AppState,
    ctx: &SecurityContext,
    caller: Uuid,
    candidate_ids: Vec<Uuid>,
) -> Result<VisibleCandidates, CanonicalError> {
    let mut visible = Vec::with_capacity(candidate_ids.len());
    for person_id in candidate_ids {
        let can_see = subchart_repo::is_target_in_visible_set(
            &state.db,
            ctx,
            caller,
            person_id,
            &state.config.org_chart_source_type,
            None,
            state.config.visibility_policy,
        )
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "profile visibility check failed");
            CanonicalError::internal("profile assembly failed").create()
        })?;
        if can_see {
            visible.push(person_id);
        }
    }
    Ok(VisibleCandidates(visible))
}

async fn resolve_person_ids(
    state: &AppState,
    ctx: &SecurityContext,
    req: &ResolveProfileRequest,
) -> Result<Vec<Uuid>, CanonicalError> {
    let value_type = req.value_type.trim();

    if value_type.is_empty() {
        return Err(ProfileError::invalid_argument()
            .with_field_violation("value_type", "value_type is required", "REQUIRED")
            .create());
    }
    if value_type != "email" && value_type != "id" && value_type != "person_id" {
        return Err(ProfileError::invalid_argument()
            .with_field_violation(
                "value_type",
                "value_type must be 'email', 'id' or 'person_id'",
                "INVALID",
            )
            .create());
    }
    if req.value.trim().is_empty() {
        return Err(ProfileError::invalid_argument()
            .with_field_violation("value", "value must not be empty", "INVALID")
            .create());
    }
    if req.value.chars().count() > 320 {
        return Err(ProfileError::invalid_argument()
            .with_field_violation("value", "value must be at most 320 characters", "INVALID")
            .create());
    }

    if value_type == "person_id" {
        return resolve_person_id_mode(state, ctx, req).await;
    }

    if value_type == "id" {
        let source_type = req.insight_source_type.as_deref().ok_or_else(|| {
            ProfileError::invalid_argument()
                .with_field_violation(
                    "insight_source_type",
                    "insight_source_type is required for value_type='id'",
                    "REQUIRED",
                )
                .create()
        })?;
        let source_id = req.insight_source_id.ok_or_else(|| {
            ProfileError::invalid_argument()
                .with_field_violation(
                    "insight_source_id",
                    "insight_source_id is required for value_type='id'",
                    "REQUIRED",
                )
                .create()
        })?;
        persons_repo::resolve_person_ids_by_source_id(
            &state.db,
            ctx,
            source_type,
            source_id,
            &req.value,
        )
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "resolve by source id failed");
            CanonicalError::internal("profile resolution failed").create()
        })
    } else {
        if req.insight_source_type.is_some() || req.insight_source_id.is_some() {
            return Err(ProfileError::invalid_argument()
                .with_field_violation(
                    "insight_source_type",
                    "insight_source_type / insight_source_id must be null for value_type='email'",
                    "INVALID",
                )
                .create());
        }
        persons_repo::resolve_person_ids_by_email(&state.db, ctx, &req.value)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "resolve by email failed");
                CanonicalError::internal("profile resolution failed").create()
            })
    }
}

async fn resolve_person_id_mode(
    state: &AppState,
    ctx: &SecurityContext,
    req: &ResolveProfileRequest,
) -> Result<Vec<Uuid>, CanonicalError> {
    if req.insight_source_type.is_some() || req.insight_source_id.is_some() {
        return Err(ProfileError::invalid_argument()
            .with_field_violation(
                "insight_source_type",
                "insight_source_type / insight_source_id must be null for value_type='person_id'",
                "INVALID",
            )
            .create());
    }

    let person_id = Uuid::parse_str(req.value.trim())
        .ok()
        .filter(|person_id| !person_id.is_nil())
        .ok_or_else(|| {
            ProfileError::invalid_argument()
                .with_field_violation(
                    "value",
                    "value must be a person UUID for value_type='person_id'",
                    "INVALID",
                )
                .create()
        })?;

    let exists = persons_repo::person_exists(&state.db, ctx, person_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "resolve by person id failed");
            CanonicalError::internal("profile resolution failed").create()
        })?;
    Ok(if exists { vec![person_id] } else { Vec::new() })
}

async fn resolve_parent(
    state: &AppState,
    ctx: &SecurityContext,
    child_person_id: Uuid,
) -> Result<Option<ParentProjection>, CanonicalError> {
    let source_type = &state.config.org_chart_source_type;

    let edges = persons_repo::current_parents_for_child(&state.db, ctx, child_person_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "fetch parent edges failed");
            CanonicalError::internal("profile assembly failed").create()
        })?;
    let Some(edge) = edges.into_iter().find(|e| &e.source_type == source_type) else {
        return Ok(None);
    };

    let parent_obs = persons_repo::fetch_person_observations(&state.db, ctx, edge.parent_person_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "fetch parent observations failed");
            CanonicalError::internal("profile assembly failed").create()
        })?;
    let parent_ids =
        persons_repo::current_source_ids_for_person(&state.db, ctx, edge.parent_person_id)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "fetch parent source ids failed");
                CanonicalError::internal("profile assembly failed").create()
            })?;

    let latest = latest_values(parent_obs);
    let source_native_id = parent_ids
        .into_iter()
        .find(|s| &s.source_type == source_type && s.source_id == edge.source_id)
        .map(|s| s.value);

    Ok(Some(ParentProjection {
        person_id: edge.parent_person_id,
        email: latest.get("email").cloned(),
        display_name: latest.get("display_name").cloned(),
        source_native_id,
    }))
}

async fn resolve_subordinates(
    state: &AppState,
    ctx: &SecurityContext,
    root_person_id: Uuid,
) -> Result<Vec<PersonResponse>, CanonicalError> {
    if !state.config.expand_subordinates {
        return Ok(Vec::new());
    }
    let mut visited = HashSet::new();
    visited.insert(root_person_id);
    hydrate_children(state, ctx, root_person_id, 0, &mut visited).await
}

/// Returns a boxed future: `hydrate_children` and `hydrate_person` are mutually
/// recursive `async fn`s, which Rust cannot size without an explicit `Box::pin`.
fn hydrate_children<'a>(
    state: &'a AppState,
    ctx: &'a SecurityContext,
    person_id: Uuid,
    depth: usize,
    visited: &'a mut HashSet<Uuid>,
) -> Pin<Box<dyn Future<Output = Result<Vec<PersonResponse>, CanonicalError>> + Send + 'a>> {
    Box::pin(async move {
        if !state.config.expand_subordinates || depth >= state.config.max_depth {
            return Ok(Vec::new());
        }
        let source_type = &state.config.org_chart_source_type;
        let edges = persons_repo::current_children_for_parent(&state.db, ctx, person_id)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "fetch child edges failed");
                CanonicalError::internal("profile assembly failed").create()
            })?;

        let mut seen = HashSet::new();
        let child_ids: Vec<Uuid> = edges
            .into_iter()
            .filter(|e| &e.source_type == source_type)
            .map(|e| e.child_person_id)
            .filter(|id| seen.insert(*id))
            .collect();

        let mut subordinates = Vec::new();
        for child_id in child_ids {
            if let Some(node) = hydrate_person(state, ctx, child_id, depth + 1, visited).await? {
                subordinates.push(node);
            }
        }
        Ok(subordinates)
    })
}

fn hydrate_person<'a>(
    state: &'a AppState,
    ctx: &'a SecurityContext,
    person_id: Uuid,
    depth: usize,
    visited: &'a mut HashSet<Uuid>,
) -> Pin<Box<dyn Future<Output = Result<Option<PersonResponse>, CanonicalError>> + Send + 'a>> {
    Box::pin(async move {
        if !visited.insert(person_id) {
            return Ok(None);
        }
        let observations = persons_repo::fetch_person_observations(&state.db, ctx, person_id)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "fetch subordinate observations failed");
                CanonicalError::internal("profile assembly failed").create()
            })?;
        if observations.is_empty() {
            return Ok(None);
        }
        let parent = resolve_parent(state, ctx, person_id).await?;
        let subordinates = hydrate_children(state, ctx, person_id, depth, visited).await?;
        Ok(Some(assemble_person(
            person_id,
            observations,
            parent,
            subordinates,
        )))
    })
}
