use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::Json;
use axum::extract::Extension;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use insight_audit::{Action, Outcome};
use serde::{Deserialize, Serialize};
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;
use utoipa::ToSchema;
use uuid::Uuid;

use super::AppState;
use super::audit;
use super::canonical_json::CanonicalJson;
use super::comma_list::{self, CommaListError, ListSpec};
use super::error::CorrectionError;
use super::gate::{self, Operator};
use super::listing::{self, CursorKind, PageLimit};
use super::source_set::SourceSet;
use crate::domain::built_in_role;
use crate::domain::person_card::{self, PersonCard};
use crate::domain::resolution::{self, BindTarget, EXCLUDED_PERSON, Target, Verb};
use crate::domain::review_queue::{
    self, EvidenceAccount, EvidenceReach, KindFilter, QueueItem, Review,
};
use crate::domain::seed::{
    Author, KnownBinding, NormalizedEmail, SourceAccountKey, address_claims,
};
use crate::domain::tenant_admin_seed::with_seed_keys;
use crate::infra::db::{ops_repo, person_roles_repo, persons_repo, resolution_repo};
use crate::infra::identity_evidence::{
    AccountEvidence, AfterAccount, CarrierRead, ClickHouseEvidenceReader, EvidenceSnapshot,
    ListedAccount,
};

const DEFAULT_ACCOUNT_SEARCH_LIMIT: u64 = 20;
const MAX_ACCOUNT_SEARCH_LIMIT: u64 = 100;

const MAX_ACCOUNT_OPERATIONS: u64 = 50;

pub(super) const MAX_BULK_ITEMS: usize = 1_000;

const MAX_COMMENT_LEN: usize = 500;

/// A source-native account, as named by the caller.
///
/// Addressing by an observed value (e-mail / username) instead of the account
/// triple is the reserved extension for importing a prepared matching table:
/// the fields arrive optional, exactly one form is required per item, a value
/// resolving to zero or several active accounts is reported per item and never
/// guessed. The response already carries per-item outcomes, so adding it does
/// not change the shape of this contract.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AccountRef {
    /// Connector type, e.g. `github`.
    pub source: String,
    /// Connector instance id.
    pub source_id: Uuid,
    /// Account id within that instance.
    pub id: String,
}

impl From<&AccountRef> for SourceAccountKey {
    fn from(r: &AccountRef) -> Self {
        Self {
            source_type: r.source.clone(),
            source_id: r.source_id,
            account_id: r.id.clone(),
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct BindItem {
    pub account: AccountRef,
    pub person_id: Uuid,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct BindRequest {
    /// One or more bindings; a prepared matching table is submitted as one call.
    pub bindings: Vec<BindItem>,
    #[serde(default)]
    #[schema(max_length = 500)]
    pub comment: String,
}
impl toolkit::api::api_dto::RequestApiDto for BindRequest {}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MergeRequest {
    /// The person being absorbed — its accounts move to the target.
    pub source_person_id: Uuid,
    /// The surviving person, named explicitly by the operator.
    pub target_person_id: Uuid,
    #[serde(default)]
    #[schema(max_length = 500)]
    pub comment: String,
}
impl toolkit::api::api_dto::RequestApiDto for MergeRequest {}

#[derive(Debug, Deserialize, ToSchema)]
pub struct AccountRequest {
    pub account: AccountRef,
    #[serde(default)]
    #[schema(max_length = 500)]
    pub comment: String,
}
impl toolkit::api::api_dto::RequestApiDto for AccountRequest {}

/// What happened to one requested account.
#[derive(Debug, Serialize, ToSchema)]
pub struct ItemResult {
    pub source: String,
    pub source_id: Uuid,
    pub account_id: String,
    /// `applied` — the binding is in force;
    /// `already_decided` — the same operator decision was already recorded;
    /// `refused` — the write could not place the row (a concurrent operation
    /// held the key); the account keeps its previous binding.
    /// Open vocabulary: value-addressed items will report their skip reasons
    /// (`ambiguous_value`, `unknown_value`) here.
    pub outcome: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CorrectionResponse {
    pub applied: usize,
    pub already_decided: usize,
    pub items: Vec<ItemResult>,
    /// Set by `detach` when the account reached the new person; absent when
    /// the write was refused, since no binding points at that id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_person_id: Option<Uuid>,
}
impl toolkit::api::api_dto::ResponseApiDto for CorrectionResponse {}

pub async fn bind(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(operator): Extension<Operator>,
    headers: HeaderMap,
    CanonicalJson(req): CanonicalJson<BindRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    reject_long_comment(&req.comment)?;
    reject_empty(req.bindings.is_empty(), "bindings")?;
    reject_oversized(req.bindings.len())?;

    let mut targets = Vec::with_capacity(req.bindings.len());
    let mut seen: HashSet<SourceAccountKey> = HashSet::with_capacity(req.bindings.len());
    for item in &req.bindings {
        let account = SourceAccountKey::from(&item.account);

        if !seen.insert(account.clone()) {
            return Err(invalid(
                "bindings",
                &format!(
                    "account {}:{} appears more than once",
                    account.source_type, account.account_id
                ),
            ));
        }

        let person = bind_target(item.person_id, "person_id")?;
        require_known_person(&state.db, &ctx, item.person_id).await?;
        targets.push(Target { account, person });
    }

    let response = apply_correction(
        &state,
        &ctx,
        &headers,
        operator.person_id(),
        targets,
        Decision {
            verb: Verb::Bind,
            target_person_id: req.bindings[0].person_id,
            source_person_id: None,
            comment: &req.comment,
        },
    )
    .await?;

    Ok(Json(response))
}

pub async fn merge(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(operator): Extension<Operator>,
    headers: HeaderMap,
    CanonicalJson(req): CanonicalJson<MergeRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    reject_long_comment(&req.comment)?;
    if req.source_person_id == req.target_person_id {
        return Err(invalid(
            "target_person_id",
            "source and target are the same person",
        ));
    }
    bind_target(req.source_person_id, "source_person_id")?;
    let target = bind_target(req.target_person_id, "target_person_id")?;
    require_known_person(&state.db, &ctx, req.source_person_id).await?;
    require_known_person(&state.db, &ctx, req.target_person_id).await?;

    let accounts = resolution_repo::accounts_of_person(&state.db, &ctx, req.source_person_id)
        .await
        .map_err(|e| internal(&e, "failed to read the person's accounts"))?;
    let targets = accounts
        .into_iter()
        .map(|account| Target {
            account,
            person: target,
        })
        .collect();

    let outcome = apply_correction(
        &state,
        &ctx,
        &headers,
        operator.person_id(),
        targets,
        Decision {
            verb: Verb::Merge,
            target_person_id: req.target_person_id,
            source_person_id: Some(req.source_person_id),
            comment: &req.comment,
        },
    )
    .await?;

    Ok(Json(outcome))
}

pub async fn detach(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(operator): Extension<Operator>,
    headers: HeaderMap,
    CanonicalJson(req): CanonicalJson<AccountRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    reject_long_comment(&req.comment)?;
    let account = SourceAccountKey::from(&req.account);
    require_known_account(&state, &ctx, &account).await?;

    let new_person_id = Uuid::now_v7();
    let targets = vec![Target {
        account,
        person: BindTarget::Person(new_person_id),
    }];

    let mut outcome = apply_correction(
        &state,
        &ctx,
        &headers,
        operator.person_id(),
        targets,
        Decision {
            verb: Verb::Detach,
            target_person_id: new_person_id,
            source_person_id: None,
            comment: &req.comment,
        },
    )
    .await?;

    if outcome.applied > 0 {
        outcome.new_person_id = Some(new_person_id);
    }

    Ok(Json(outcome))
}

pub async fn exclude(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(operator): Extension<Operator>,
    headers: HeaderMap,
    CanonicalJson(req): CanonicalJson<AccountRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    reject_long_comment(&req.comment)?;
    let account = SourceAccountKey::from(&req.account);
    require_known_account(&state, &ctx, &account).await?;

    let excluded = BindTarget::Excluded;
    let targets = vec![Target {
        account,
        person: excluded,
    }];

    let outcome = apply_correction(
        &state,
        &ctx,
        &headers,
        operator.person_id(),
        targets,
        Decision {
            verb: Verb::Exclude,
            target_person_id: excluded.person_id(),
            source_person_id: None,
            comment: &req.comment,
        },
    )
    .await?;

    Ok(Json(outcome))
}

struct Decision<'a> {
    verb: Verb,
    target_person_id: Uuid,
    source_person_id: Option<Uuid>,
    comment: &'a str,
}

async fn apply_correction(
    state: &AppState,
    ctx: &SecurityContext,
    headers: &HeaderMap,
    operator: Uuid,
    targets: Vec<Target>,
    decision: Decision<'_>,
) -> Result<CorrectionResponse, CanonicalError> {
    require_owner_for_an_owner(state, ctx, operator, &targets, &decision).await?;
    let Decision {
        verb,
        target_person_id,
        source_person_id,
        comment,
    } = decision;

    let accounts: Vec<SourceAccountKey> = targets.iter().map(|t| t.account.clone()).collect();
    let current = resolution_repo::current_bindings(&state.db, ctx, &accounts)
        .await
        .map_err(|e| internal(&e, "failed to read current bindings"))?;

    let pairs: Vec<_> = targets
        .iter()
        .map(|t| (t, current.get(&t.account).copied()))
        .collect();
    let rows = resolution::build_rows(pairs, operator, verb, chrono::Utc::now().naive_utc());

    let written: Vec<usize> = targets
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            rows.iter()
                .any(|r| r.account == t.account && r.person_id == t.person.person_id())
        })
        .map(|(index, _)| index)
        .collect();
    let landed = write_rows(state, ctx, rows).await?;

    let mut outcomes = vec![OUTCOME_ALREADY_DECIDED; targets.len()];
    for (slot, index) in written.iter().enumerate() {
        outcomes[*index] = if landed.get(slot).copied().unwrap_or(false) {
            OUTCOME_APPLIED
        } else {
            OUTCOME_REFUSED
        };
    }

    let items: Vec<ItemResult> = targets
        .iter()
        .zip(&outcomes)
        .map(|(t, outcome)| ItemResult {
            source: t.account.source_type.clone(),
            source_id: t.account.source_id,
            account_id: t.account.account_id.clone(),
            outcome: (*outcome).to_owned(),
        })
        .collect();

    let operation_id = journal(
        state,
        ctx,
        operator,
        verb,
        target_person_id,
        comment,
        &items,
    )
    .await;
    audit::record_outcome(
        state,
        ctx,
        headers,
        audit_action(verb),
        correction_outcome(&items),
        (audit::PERSON, target_person_id),
        correction_details(&items, operation_id, source_person_id),
    );

    let applied = count_items(&items, OUTCOME_APPLIED);
    if applied > 0 {
        let config = state.config.clone();
        tokio::spawn(async move { publish_correction(&config).await });
    }

    Ok(CorrectionResponse {
        applied,
        already_decided: count_items(&items, OUTCOME_ALREADY_DECIDED),
        items,
        new_person_id: None,
    })
}

async fn require_owner_for_an_owner(
    state: &AppState,
    ctx: &SecurityContext,
    caller: Uuid,
    targets: &[Target],
    decision: &Decision<'_>,
) -> Result<(), CanonicalError> {
    let accounts: Vec<SourceAccountKey> = targets.iter().map(|t| t.account.clone()).collect();
    let (holders, in_force) = tokio::try_join!(
        resolution_repo::persons_behind_accounts(&state.db, ctx, &accounts),
        person_roles_repo::built_in_assignments(&state.db, ctx),
    )
    .map_err(|e| internal(&e, "failed to verify caller permissions"))?;

    let persons: Vec<Uuid> = targets
        .iter()
        .map(|t| t.person.person_id())
        .chain(holders)
        .chain([decision.target_person_id])
        .chain(decision.source_person_id)
        .collect();
    built_in_role::check_correction(&persons, caller, &in_force).map_err(|_| {
        gate::log_owner_required(ctx, caller);
        CorrectionError::permission_denied()
            .with_reason("owner_role_required")
            .create()
    })
}

async fn publish_correction(config: &crate::config::GearConfig) {
    use crate::sync_runner::{self, SyncRunError};
    match sync_runner::run(config, false).await {
        Ok(outcome) => tracing::info!(?outcome, "persons-sync published the corrected log"),
        Err(SyncRunError::LockBusy) => tracing::warn!(
            "publish lock stayed busy past the wait; the correction reaches the resolver with \
             the next publish"
        ),
        Err(SyncRunError::Guard(msg)) => {
            tracing::warn!(%msg, "persons-sync refused the post-correction publish");
        }
        Err(SyncRunError::Failed(e)) => tracing::warn!(
            error = %format!("{e:#}"),
            "publishing the correction failed; the resolver snapshot is stale until the next publish"
        ),
    }
}

fn audit_action(verb: Verb) -> Action {
    match verb {
        Verb::Bind => Action::IdentityBound,
        Verb::Merge => Action::IdentityMerged,
        Verb::Detach => Action::IdentityDetached,
        Verb::Exclude => Action::IdentityExcluded,
    }
}

fn correction_outcome(items: &[ItemResult]) -> Outcome {
    let refused_only =
        count_items(items, OUTCOME_APPLIED) == 0 && count_items(items, OUTCOME_REFUSED) > 0;
    if refused_only {
        Outcome::Failure
    } else {
        Outcome::Success
    }
}

fn correction_details(
    items: &[ItemResult],
    operation_id: Option<Uuid>,
    source_person_id: Option<Uuid>,
) -> serde_json::Value {
    let mut details = tally(items);
    details["operation_id"] = serde_json::json!(operation_id);
    details["accounts"] = items
        .iter()
        .map(|i| {
            serde_json::json!({
                "source": i.source,
                "source_id": i.source_id,
                "account_id": i.account_id,
                "outcome": i.outcome,
            })
        })
        .collect();
    if let Some(source) = source_person_id {
        details["source_person_id"] = serde_json::json!(source);
    }
    details
}

fn tally(items: &[ItemResult]) -> serde_json::Value {
    serde_json::json!({
        "applied": count_items(items, OUTCOME_APPLIED),
        "already_decided": count_items(items, OUTCOME_ALREADY_DECIDED),
        "refused": count_items(items, OUTCOME_REFUSED),
    })
}

fn count_items(items: &[ItemResult], wanted: &str) -> usize {
    items.iter().filter(|i| i.outcome == wanted).count()
}

async fn write_rows(
    state: &AppState,
    ctx: &SecurityContext,
    rows: Vec<resolution::BindingRow>,
) -> Result<Vec<bool>, CanonicalError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let appended = append(state, ctx, &rows).await?;
    if appended == rows.len() as u64 {
        return Ok(vec![true; rows.len()]);
    }

    let mut present = present_rows(state, ctx, &rows).await?;

    let missing = resolution::missing(&rows, &present);
    if missing.is_empty() {
        return Ok(present);
    }

    let retry = resolution::restamp(&missing, chrono::Utc::now().naive_utc());
    append(state, ctx, &retry).await?;

    let recovered = present_rows(state, ctx, &retry).await?;
    resolution::apply_recovery(&mut present, &recovered);

    let refused = present.iter().filter(|landed| !**landed).count();
    if refused > 0 {
        tracing::warn!(
            refused,
            "identity correction: rows the database refused twice"
        );
    }
    Ok(present)
}

async fn append(
    state: &AppState,
    ctx: &SecurityContext,
    rows: &[resolution::BindingRow],
) -> Result<u64, CanonicalError> {
    resolution_repo::append_bindings(&state.db, ctx, rows)
        .await
        .map_err(|e| internal(&e, "failed to append the correction"))
}

async fn present_rows(
    state: &AppState,
    ctx: &SecurityContext,
    rows: &[resolution::BindingRow],
) -> Result<Vec<bool>, CanonicalError> {
    resolution_repo::present_rows(&state.db, ctx, rows)
        .await
        .map_err(|e| internal(&e, "failed to verify the correction"))
}

async fn journal(
    state: &AppState,
    ctx: &SecurityContext,
    operator: Uuid,
    verb: Verb,
    target_person_id: Uuid,
    comment: &str,
    items: &[ItemResult],
) -> Option<Uuid> {
    let summary = tally(items);
    let request = serde_json::json!({
        "verb": verb.reason_code(),
        "target_person_id": target_person_id,
        "comment": comment,
        "accounts": items.iter().map(|i| serde_json::json!({
            "source": i.source,
            "source_id": i.source_id,
            "account_id": i.account_id,
            "outcome": i.outcome,
        })).collect::<Vec<_>>(),
    });

    let operation_id = Uuid::now_v7();
    let journalled = async {
        ops_repo::enqueue(
            &state.db,
            operation_id,
            RESOLUTION_OP,
            ctx,
            operator,
            Some(&request.to_string()),
        )
        .await?;
        ops_repo::try_start(&state.db, operation_id).await?;
        ops_repo::complete(&state.db, operation_id, &summary.to_string()).await
    }
    .await;

    if let Err(e) = journalled {
        tracing::error!(error = %e, "identity correction: journalling failed");
        return None;
    }
    Some(operation_id)
}

pub const RESOLUTION_OP: &str = "identity-correction";

const OUTCOME_APPLIED: &str = "applied";
const OUTCOME_ALREADY_DECIDED: &str = "already_decided";
const OUTCOME_REFUSED: &str = "refused";

async fn require_known_account(
    state: &AppState,
    ctx: &SecurityContext,
    account: &SourceAccountKey,
) -> Result<(), CanonicalError> {
    let bindings = resolution_repo::current_bindings(&state.db, ctx, std::slice::from_ref(account))
        .await
        .map_err(|e| internal(&e, "failed to read current bindings"))?;
    if !bindings.is_empty() {
        return Ok(());
    }

    let reader = evidence_reader(state, ctx);
    let observed = reader
        .has_account(account)
        .await
        .map_err(|e| internal(&e, "failed to check connector evidence"))?;
    if observed {
        return Ok(());
    }

    Err(CorrectionError::not_found("account not found")
        .with_resource(format!(
            "{}:{}:{}",
            account.source_type, account.source_id, account.account_id
        ))
        .create())
}

async fn require_known_person(
    db: &sea_orm::DatabaseConnection,
    ctx: &SecurityContext,
    person_id: Uuid,
) -> Result<(), CanonicalError> {
    let known = resolution_repo::person_exists(db, ctx, person_id)
        .await
        .map_err(|e| internal(&e, "failed to check the person"))?;
    if known {
        return Ok(());
    }
    Err(CorrectionError::not_found("person not found")
        .with_resource(person_id.to_string())
        .create())
}

fn bind_target(person_id: Uuid, field: &str) -> Result<BindTarget, CanonicalError> {
    if person_id == EXCLUDED_PERSON {
        return Err(invalid(
            field,
            "the reserved excluded person cannot take part in a correction; use the exclude verb",
        ));
    }
    Ok(BindTarget::Person(person_id))
}

fn reject_long_query(needle: &str) -> Result<(), CanonicalError> {
    if needle.chars().count() > listing::MAX_QUERY_CHARS {
        return Err(invalid(
            "q",
            &format!(
                "at most {} characters are accepted",
                listing::MAX_QUERY_CHARS
            ),
        ));
    }
    Ok(())
}

fn reject_long_comment(comment: &str) -> Result<(), CanonicalError> {
    if comment.chars().count() > MAX_COMMENT_LEN {
        return Err(invalid(
            "comment",
            &format!("at most {MAX_COMMENT_LEN} characters are accepted"),
        ));
    }
    Ok(())
}

fn reject_empty(is_empty: bool, field: &str) -> Result<(), CanonicalError> {
    if is_empty {
        return Err(invalid(field, "must not be empty"));
    }
    Ok(())
}

fn reject_oversized(len: usize) -> Result<(), CanonicalError> {
    if len > MAX_BULK_ITEMS {
        return Err(invalid(
            "bindings",
            &format!("at most {MAX_BULK_ITEMS} bindings per call"),
        ));
    }
    Ok(())
}

fn invalid(field: &str, message: &str) -> CanonicalError {
    CorrectionError::invalid_argument()
        .with_field_violation(field, message, "INVALID")
        .create()
}

fn internal(error: &anyhow::Error, message: &str) -> CanonicalError {
    if let Some(refusal) = super::error::quota_refusal(message, error) {
        return refusal;
    }
    tracing::error!(error = %error, "{message}");
    CanonicalError::internal(message).create()
}

fn bindings_beyond_ceiling() -> CanonicalError {
    tracing::error!(
        cap = resolution_repo::MAX_TENANT_BINDINGS,
        "review queue: the tenant holds more bindings than this surface reads; \
         refusing to classify accounts whose binding may sit past the ceiling"
    );
    CanonicalError::internal("the tenant holds more identity bindings than the review queue reads")
        .create()
}

#[derive(Debug, Deserialize)]
pub struct AttentionParams {
    pub source: Option<String>,
    pub kind: Option<String>,
    pub limit: PageLimit,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct QueueItemResponse {
    /// `contested` | `binding_conflict` | `provisioned_at_login` |
    /// `minted_from_roster` | `no_source_id` | `no_evidence`.
    pub kind: String,
    pub source: String,
    pub source_id: Uuid,
    pub account_id: String,
    pub email: Option<String>,
    pub username: Option<String>,
    /// How the source describes the account. Nothing here is matchable — it is
    /// what lets an operator recognise whose account this is when automation
    /// cannot, which is exactly the case for the ones only they can bind.
    pub display_name: Option<String>,
    pub job_title: Option<String>,
    pub department: Option<String>,
    pub status: Option<String>,
    pub manager_email: Option<String>,
    /// Who holds the account right now. Absent = nobody, which is what an
    /// unbound account on the queue means; present, it names which of the
    /// candidates below is the one being disagreed with.
    pub bound_to: Option<Uuid>,
    /// Persons this account could belong to, if any are known — hydrated into
    /// cards so the operator UI never has to resolve bare ids itself.
    pub candidates: Vec<PersonSummaryResponse>,
}

/// A person as operator surfaces display them: enough to recognise and pick,
/// nothing more. Every field but the id may be null — a person the journal
/// knows only through bindings still appears, as the id alone.
#[derive(Debug, Serialize, ToSchema)]
pub struct PersonSummaryResponse {
    pub person_id: Uuid,
    /// The journal holds nothing but an automatic mint for this person — a
    /// sign-in that needed somebody to enter as, or a roster listing an account
    /// with no address. They may duplicate one the roster knows, so they are not
    /// a merge target: the history is on the other side.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub provisional: bool,
    pub email: Option<String>,
    /// Source-native handle (e.g. a git login) — often the only recognisable
    /// field of an identity no HR system has observed yet.
    pub username: Option<String>,
    pub display_name: Option<String>,
    pub job_title: Option<String>,
    pub status: Option<String>,
}

impl From<PersonCard> for PersonSummaryResponse {
    fn from(card: PersonCard) -> Self {
        Self {
            person_id: card.person_id,
            provisional: false,
            email: card.email,
            username: card.username,
            display_name: card.display_name,
            job_title: card.job_title,
            status: card.status,
        }
    }
}

pub async fn mark_provisional(
    state: &AppState,
    ctx: &SecurityContext,
    people: &mut [PersonSummaryResponse],
) -> Result<(), CanonicalError> {
    let ids: Vec<Uuid> = people.iter().map(|p| p.person_id).collect();
    let provisional = persons_repo::provisional_persons(&state.db, ctx, &ids)
        .await
        .map_err(|e| internal(&e, "failed to read which persons are provisional"))?;

    for person in people {
        person.provisional = provisional.contains(&person.person_id);
    }
    Ok(())
}

/// How the tenant's observed accounts are split across the resolution states.
///
/// Deliberately no person total. A journal-wide count answers "how many ids have
/// we ever written", which after a merge never falls and after a detach only
/// rises — so it read as a roster size while measuring something else. A figure
/// that would have to be explained every time it is read is worse than none.
#[derive(Debug, Serialize, ToSchema)]
pub struct ResolutionRatesResponse {
    pub observed: usize,
    pub bound: usize,
    pub pending: usize,
    pub no_source_id: usize,
    pub no_evidence: usize,
    pub excluded: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AttentionResponse {
    pub items: Vec<QueueItemResponse>,
    pub rates: ResolutionRatesResponse,
    /// The evidence read hit its safety cap: the queue and the rates describe
    /// only the first accounts of the tenant, not all of them. Consumers must
    /// not present these numbers as tenant-wide. (The binding read cannot be a
    /// prefix — a partial one would misclassify, so it fails the request.)
    /// A second claimant of an address can be beyond the cap. The queue then
    /// lists an unbound account as `contested` when one person claims its
    /// address, with that person as the only candidate.
    pub truncated: bool,
    /// `limit` cut the item list — more accounts await a decision than are
    /// listed here. Distinct from `truncated`: the rates stay whole-tenant,
    /// only this page is short.
    pub items_truncated: bool,
}
impl toolkit::api::api_dto::ResponseApiDto for AttentionResponse {}

pub async fn attention(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    _: Extension<Operator>,
    axum::extract::Query(params): axum::extract::Query<AttentionParams>,
) -> Result<impl IntoResponse, CanonicalError> {
    let sources = parse_sources(params.source.as_deref())?;
    let kinds = parse_kinds(params.kind.as_deref())?;
    let (review, truncated) = build_review(&state, &ctx).await?;

    let limit = usize::try_from(params.limit.clamp(DEFAULT_QUEUE_LIMIT, MAX_QUEUE_LIMIT))
        .unwrap_or(usize::MAX);
    let (page, items_truncated) = queue_page(review.items, &sources, &kinds, limit);

    let cards = candidate_cards(state.as_ref(), &ctx, &page).await?;
    let candidate_ids: Vec<Uuid> = page
        .iter()
        .flat_map(|i| i.candidates.iter().copied())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let provisional = persons_repo::provisional_persons(&state.db, &ctx, &candidate_ids)
        .await
        .map_err(|e| internal(&e, "failed to read which persons are provisional"))?;

    let items = page
        .into_iter()
        .map(|i| QueueItemResponse {
            kind: i.kind.label().to_owned(),
            source: i.account.source_type,
            source_id: i.account.source_id,
            account_id: i.account.account_id,
            email: i.email,
            username: i.username,
            display_name: i.description.display_name,
            job_title: i.description.job_title,
            department: i.description.department,
            status: i.description.status,
            manager_email: i.description.manager_email,
            bound_to: i.bound_to,
            candidates: person_card::in_requested_order(&i.candidates, &cards)
                .into_iter()
                .map(|card| {
                    let is_provisional = provisional.contains(&card.person_id);
                    PersonSummaryResponse {
                        provisional: is_provisional,
                        ..PersonSummaryResponse::from(card)
                    }
                })
                .collect(),
        })
        .collect();

    Ok(Json(AttentionResponse {
        items,
        rates: ResolutionRatesResponse {
            observed: review.rates.observed,
            bound: review.rates.bound,
            pending: review.rates.pending,
            no_source_id: review.rates.no_source_id,
            no_evidence: review.rates.no_evidence,
            excluded: review.rates.excluded,
        },
        truncated,
        items_truncated,
    }))
}

/// One decision in an account's history.
#[derive(Debug, Serialize, ToSchema)]
pub struct HistoryEntry {
    pub person_id: Uuid,
    /// The person this decision pointed at, as a card when one is known.
    pub person: Option<PersonSummaryResponse>,
    pub author_person_id: Uuid,
    /// The operator who decided it; absent for automation, which has no card.
    pub author: Option<PersonSummaryResponse>,
    /// `true` when a person made this decision, `false` for automation.
    pub by_operator: bool,
    pub reason: Option<String>,
    pub recorded_at: String,
}

/// One operator call that named this account.
///
/// The binding journal says what a decision did; this says who ran it, the
/// reason they gave, and how far it reached — a merge lands one row here and
/// one in every other account it moved.
#[derive(Debug, Serialize, ToSchema)]
pub struct AccountOperationResponse {
    pub operation_id: Uuid,
    /// `operator-bind` | `operator-merge` | `operator-detach` | `operator-exclude`.
    pub verb: String,
    pub author_person_id: Uuid,
    /// The author as a card, when the journal knows them by more than an id.
    pub author: Option<PersonSummaryResponse>,
    /// What the operator typed, when they typed anything.
    pub comment: Option<String>,
    /// Accounts the call named, this one included.
    pub accounts_touched: usize,
    /// What the call did to THIS account: `applied` | `already_decided` |
    /// `refused`. A refusal changed nothing and still belongs in the trail.
    pub outcome: Option<String>,
    pub recorded_at: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AccountBindingResponse {
    pub source: String,
    pub source_id: Uuid,
    pub account_id: String,
    /// The binding in force now, if the account has one.
    pub person_id: Option<Uuid>,
    pub history: Vec<HistoryEntry>,
    /// Operator calls that named this account, newest first. Absent from the
    /// binding journal by design: one call can move many accounts, and only
    /// the call knows why it was made.
    pub operations: Vec<AccountOperationResponse>,
}
impl toolkit::api::api_dto::ResponseApiDto for AccountBindingResponse {}

/// One account as a search answers for it: what it is, and whose it is.
#[derive(Debug, Serialize, ToSchema)]
pub struct AccountMatchResponse {
    pub source: String,
    pub source_id: Uuid,
    pub account_id: String,
    pub email: Option<String>,
    pub username: Option<String>,
    pub display_name: Option<String>,
    /// The person holding it, hydrated. Absent means nobody holds it yet —
    /// except when `excluded` is set, which is a different fact entirely.
    pub person: Option<PersonSummaryResponse>,
    /// The person that the addresses of an unbound account name. Absent when
    /// the account has a binding, or when its addresses name two or more
    /// persons.
    pub address_holder: Option<PersonSummaryResponse>,
    /// The account is deliberately excluded from person metrics (a bot, CI, a
    /// service account). Without this an exclusion — an operator's recorded
    /// decision — would read as "bound to nobody" and invite undoing it.
    pub excluded: bool,
    /// `true` when a person decided this binding rather than automation.
    pub bound_by_operator: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AccountSearchResponse {
    pub items: Vec<AccountMatchResponse>,
    /// Pass back as `?cursor=` for the next page; absent on the last one. Only
    /// valid for the query that issued it — narrowing `q` starts over.
    pub next_cursor: Option<String>,
    /// The page could not read every account that carries its addresses. No
    /// item of this page names an `address_holder`, also where one exists.
    pub address_holders_withheld: bool,
}
impl toolkit::api::api_dto::ResponseApiDto for AccountSearchResponse {}

#[derive(Debug, Deserialize)]
pub struct AccountSearchParams {
    pub q: Option<String>,
    pub source: Option<String>,
    pub limit: PageLimit,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct AccountPageKey {
    order_label: String,
    source: String,
    source_id: String,
    account_id: String,
}

impl listing::PagePosition for AccountPageKey {
    const KIND: CursorKind = CursorKind::ObservedAccounts;
}

pub async fn search_accounts(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    _: Extension<Operator>,
    axum::extract::Query(params): axum::extract::Query<AccountSearchParams>,
) -> Result<impl IntoResponse, CanonicalError> {
    let tenant = ctx.subject_tenant_id();

    let needle = params.q.unwrap_or_default().trim().to_owned();
    reject_long_query(&needle)?;
    let sources = parse_sources(params.source.as_deref())?;
    let scope = account_cursor_scope(&needle, &sources);
    let limit = params
        .limit
        .clamp(DEFAULT_ACCOUNT_SEARCH_LIMIT, MAX_ACCOUNT_SEARCH_LIMIT);
    let resume = account_resume_from(params.cursor.as_deref(), tenant, &scope)?;

    let reader = evidence_reader(&state, &ctx);
    let page = reader
        .list(
            (!needle.is_empty()).then_some(needle.as_str()),
            sources.as_slice(),
            resume.as_ref().map(|key| AfterAccount {
                order_label: &key.order_label,
                source_type: &key.source,
                source_id: &key.source_id,
                account_id: &key.account_id,
            }),
            limit,
        )
        .await
        .map_err(|e| internal(&e, "failed to read the observed accounts"))?;

    let next_cursor = page
        .more
        .then(|| next_account_cursor(page.accounts.last(), tenant, &scope))
        .transpose()?
        .flatten();

    let found: Vec<AccountEvidence> = page.accounts.into_iter().map(|row| row.evidence).collect();
    let keys: Vec<SourceAccountKey> = found.iter().map(|e| e.account.clone()).collect();
    let bindings = resolution_repo::current_bindings(&state.db, &ctx, &keys)
        .await
        .map_err(|e| internal(&e, "failed to read current bindings"))?;

    let holders = address_holders(&state, &ctx, &reader, &found, &bindings).await?;
    let address_holders_withheld = holders.is_none();
    let holders = holders.unwrap_or_default();

    let person_ids: Vec<Uuid> = bindings
        .values()
        .map(|b| b.person_id)
        .chain(holders.values().copied())
        .filter(|id| *id != EXCLUDED_PERSON)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let cards = persons_repo::person_cards(&state.db, &ctx, &person_ids)
        .await
        .map_err(|e| internal(&e, "failed to hydrate the holders"))?;
    let provisional = persons_repo::provisional_persons(&state.db, &ctx, &person_ids)
        .await
        .map_err(|e| internal(&e, "failed to read which persons are provisional"))?;

    let items = found
        .into_iter()
        .map(|account| {
            let binding = bindings.get(&account.account);
            let holder = holders.get(&account.account);
            AccountMatchResponse {
                source: account.account.source_type,
                source_id: account.account.source_id,
                account_id: account.account.account_id,
                email: account.email,
                username: account.username,
                display_name: account.description.display_name,
                person: binding
                    .filter(|b| b.person_id != EXCLUDED_PERSON)
                    .map(|b| person_summary(b.person_id, &cards, &provisional)),
                address_holder: holder.map(|id| person_summary(*id, &cards, &provisional)),
                excluded: binding.is_some_and(|b| b.person_id == EXCLUDED_PERSON),
                bound_by_operator: binding.is_some_and(KnownBinding::is_operator_authored),
            }
        })
        .collect();

    Ok(Json(AccountSearchResponse {
        items,
        next_cursor,
        address_holders_withheld,
    }))
}

async fn address_holders(
    state: &AppState,
    ctx: &SecurityContext,
    reader: &ClickHouseEvidenceReader,
    found: &[AccountEvidence],
    bindings: &HashMap<SourceAccountKey, KnownBinding>,
) -> Result<Option<HashMap<SourceAccountKey, Uuid>>, CanonicalError> {
    let addresses: Vec<NormalizedEmail> = found
        .iter()
        .filter(|account| !bindings.contains_key(&account.account))
        .flat_map(|account| account.emails.iter().cloned())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let read = reader
        .address_carriers(&addresses)
        .await
        .map_err(|e| internal(&e, "failed to read the accounts that carry the addresses"))?;
    let CarrierRead::Complete(carriers) = read else {
        return Ok(None);
    };

    let carrier_keys: Vec<SourceAccountKey> = carriers.iter().map(|c| c.account.clone()).collect();
    let carrier_bindings =
        resolution_repo::current_bindings(&state.db, ctx, &with_seed_keys(&carrier_keys))
            .await
            .map_err(|e| internal(&e, "failed to read the bindings of the address carriers"))?;
    let claims = address_claims(
        carriers.iter().map(|c| (&c.account, c.emails.as_slice())),
        &carrier_bindings,
    );

    let holders = found
        .iter()
        .filter_map(|account| {
            let holder = review_queue::address_holder(
                &account.emails,
                bindings.get(&account.account),
                &claims,
            )?;
            Some((account.account.clone(), holder))
        })
        .collect();

    Ok(Some(holders))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SourcesResponse {
    pub items: Vec<String>,
}
impl toolkit::api::api_dto::ResponseApiDto for SourcesResponse {}

pub async fn sources(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    _: Extension<Operator>,
) -> Result<impl IntoResponse, CanonicalError> {
    let items = evidence_reader(&state, &ctx)
        .sources()
        .await
        .map_err(|e| internal(&e, "failed to read the sources"))?;

    Ok(Json(SourcesResponse { items }))
}

fn person_summary(
    person_id: Uuid,
    cards: &HashMap<Uuid, PersonCard>,
    provisional: &HashSet<Uuid>,
) -> PersonSummaryResponse {
    let card = cards
        .get(&person_id)
        .cloned()
        .unwrap_or_else(|| PersonCard::empty(person_id));

    PersonSummaryResponse {
        provisional: provisional.contains(&person_id),
        ..PersonSummaryResponse::from(card)
    }
}

fn parse_sources(raw: Option<&str>) -> Result<SourceSet, CanonicalError> {
    SourceSet::parse(raw).map_err(|e| invalid_list(&e))
}

fn parse_kinds(raw: Option<&str>) -> Result<KindFilter, CanonicalError> {
    comma_list::parse(raw, KIND_SPEC)
        .map(|labels| KindFilter::from_labels(&labels))
        .map_err(|e| invalid_list(&e))
}

fn invalid_list(error: &CommaListError) -> CanonicalError {
    let (CommaListError::EntryTooLong { field, .. } | CommaListError::TooManyEntries { field, .. }) =
        error;

    invalid(field, &error.to_string())
}

fn queue_page(
    items: Vec<QueueItem>,
    sources: &SourceSet,
    kinds: &KindFilter,
    limit: usize,
) -> (Vec<QueueItem>, bool) {
    let narrowed = review_queue::narrow(items, sources.as_slice(), kinds);
    let truncated = narrowed.len() > limit;

    (narrowed.into_iter().take(limit).collect(), truncated)
}

fn account_cursor_scope(needle: &str, sources: &SourceSet) -> String {
    format!("{}{needle}", sources.cursor_scope())
}

fn account_resume_from(
    cursor: Option<&str>,
    tenant: Uuid,
    scope: &str,
) -> Result<Option<AccountPageKey>, CanonicalError> {
    let Some(cursor) = cursor.map(str::trim).filter(|c| !c.is_empty()) else {
        return Ok(None);
    };

    super::listing::decode_cursor::<AccountPageKey>(cursor, tenant, scope)
        .map(Some)
        .map_err(|rejected| invalid("cursor", rejected.message()))
}

fn next_account_cursor(
    last: Option<&ListedAccount>,
    tenant: Uuid,
    scope: &str,
) -> Result<Option<String>, CanonicalError> {
    last.map(|row| {
        super::listing::encode_cursor(
            tenant,
            scope,
            &AccountPageKey {
                order_label: row.order_label.clone(),
                source: row.evidence.account.source_type.clone(),
                source_id: row.evidence.account.source_id.to_string(),
                account_id: row.evidence.account.account_id.clone(),
            },
        )
    })
    .transpose()
    .map_err(|e| {
        tracing::error!(error = %e, "failed to issue an account page cursor");
        CanonicalError::internal("failed to list the observed accounts").create()
    })
}

pub async fn account_binding(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    _: Extension<Operator>,
    axum::extract::Path((source, source_id, account_id)): axum::extract::Path<(
        String,
        Uuid,
        String,
    )>,
) -> Result<impl IntoResponse, CanonicalError> {
    let account = SourceAccountKey {
        source_type: source.clone(),
        source_id,
        account_id: account_id.clone(),
    };
    let history = resolution_repo::binding_history(&state.db, &ctx, &account)
        .await
        .map_err(|e| internal(&e, "failed to read the binding history"))?;

    let operations = ops_repo::corrections_for_account(
        &state.db,
        &ctx,
        RESOLUTION_OP,
        &source,
        source_id,
        &account_id,
        MAX_ACCOUNT_OPERATIONS,
    )
    .await
    .map_err(|e| internal(&e, "failed to read the account's operations"))?;

    let named: Vec<Uuid> = history
        .iter()
        .flat_map(|h| [h.person_id, h.author_person_id])
        .chain(operations.iter().map(|o| o.author_person_id))
        .filter(|id| !id.is_nil())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let cards = persons_repo::person_cards(&state.db, &ctx, &named)
        .await
        .map_err(|e| internal(&e, "failed to read the persons named in the trail"))?;
    let card_of = |id: Uuid| cards.get(&id).cloned().map(PersonSummaryResponse::from);

    let entries: Vec<HistoryEntry> = history
        .iter()
        .map(|h| HistoryEntry {
            person_id: h.person_id,
            person: card_of(h.person_id),
            author_person_id: h.author_person_id,
            author: card_of(h.author_person_id),
            by_operator: matches!(Author::from_wire(h.author_person_id), Author::Operator(_)),
            reason: h.reason.clone(),
            recorded_at: super::datetime::fmt_ts(h.created_at),
        })
        .collect();

    let calls = operations
        .iter()
        .map(|op| account_operation(op, &account, card_of(op.author_person_id)))
        .collect();

    Ok(Json(AccountBindingResponse {
        source,
        source_id,
        account_id,
        person_id: history.first().map(|h| h.person_id),
        history: entries,
        operations: calls,
    }))
}

fn account_operation(
    op: &ops_repo::Operation,
    account: &SourceAccountKey,
    author: Option<PersonSummaryResponse>,
) -> AccountOperationResponse {
    let request: serde_json::Value = op
        .request_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or(serde_json::Value::Null);
    let accounts = request
        .get("accounts")
        .and_then(serde_json::Value::as_array)
        .map_or(&[][..], Vec::as_slice);

    AccountOperationResponse {
        operation_id: op.operation_id,
        verb: request
            .get("verb")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        author_person_id: op.author_person_id,
        author,
        comment: request
            .get("comment")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned),
        accounts_touched: accounts.len(),
        outcome: accounts
            .iter()
            .find(|entry| names_account(entry, account))
            .and_then(|entry| entry.get("outcome"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        recorded_at: super::datetime::fmt_ts(op.started_at),
    }
}

fn names_account(entry: &serde_json::Value, account: &SourceAccountKey) -> bool {
    entry.get("source").and_then(serde_json::Value::as_str) == Some(&account.source_type)
        && entry.get("account_id").and_then(serde_json::Value::as_str) == Some(&account.account_id)
        && entry.get("source_id").and_then(serde_json::Value::as_str)
            == Some(&account.source_id.to_string())
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PersonAccountEntry {
    pub source: String,
    pub source_id: Uuid,
    pub account_id: String,
    pub email: Option<String>,
    pub username: Option<String>,
    /// `true` when the account's current binding was made by a person.
    pub bound_by_operator: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PersonAccountsResponse {
    pub person_id: Uuid,
    pub accounts: Vec<PersonAccountEntry>,
}
impl toolkit::api::api_dto::ResponseApiDto for PersonAccountsResponse {}

pub async fn person_accounts(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    _: Extension<Operator>,
    axum::extract::Path(person_id): axum::extract::Path<Uuid>,
) -> Result<impl IntoResponse, CanonicalError> {
    let accounts = resolution_repo::accounts_of_person(&state.db, &ctx, person_id)
        .await
        .map_err(|e| internal(&e, "failed to read the person's accounts"))?;
    let bindings = resolution_repo::current_bindings(&state.db, &ctx, &accounts)
        .await
        .map_err(|e| internal(&e, "failed to read current bindings"))?;
    let evidence = read_evidence(&state, &ctx).await?;
    let by_account: HashMap<&SourceAccountKey, &AccountEvidence> =
        evidence.accounts.iter().map(|e| (&e.account, e)).collect();

    let entries = accounts
        .iter()
        .map(|account| {
            let observed = by_account.get(account).copied();
            PersonAccountEntry {
                source: account.source_type.clone(),
                source_id: account.source_id,
                account_id: account.account_id.clone(),
                email: observed.and_then(|e| e.email.clone()),
                username: observed.and_then(|e| e.username.clone()),
                bound_by_operator: bindings
                    .get(account)
                    .is_some_and(crate::domain::seed::KnownBinding::is_operator_authored),
            }
        })
        .collect();

    Ok(Json(PersonAccountsResponse {
        person_id,
        accounts: entries,
    }))
}

const DEFAULT_QUEUE_LIMIT: u64 = 100;
const MAX_QUEUE_LIMIT: u64 = 1_000;

const KIND_SPEC: ListSpec = ListSpec {
    field: "kind",
    max_entries: 20,
    max_chars: 40,
};

async fn build_review(
    state: &AppState,
    ctx: &SecurityContext,
) -> Result<(Review, bool), CanonicalError> {
    let evidence = read_evidence(state, ctx).await?;
    let bindings = resolution_repo::current_bindings_in_tenant(
        &state.db,
        ctx,
        resolution_repo::Ceiling::Bounded(resolution_repo::MAX_TENANT_BINDINGS),
    )
    .await
    .map_err(|e| internal(&e, "failed to read current bindings"))?;
    if bindings.truncated {
        return Err(bindings_beyond_ceiling());
    }
    let truncated = evidence.truncated;
    let reach = if truncated {
        EvidenceReach::Prefix
    } else {
        EvidenceReach::Whole
    };

    let observed: Vec<EvidenceAccount> = evidence
        .accounts
        .into_iter()
        .map(|e| EvidenceAccount {
            account: e.account,
            email: e.email,
            emails: e.emails,
            username: e.username,
            description: e.description,
            is_closed: e.is_closed,
            states_binding_id: e.states_binding_id,
        })
        .collect();

    Ok((
        review_queue::build(&observed, reach, &bindings.by_account),
        truncated,
    ))
}

async fn candidate_cards(
    state: &AppState,
    ctx: &SecurityContext,
    page: &[review_queue::QueueItem],
) -> Result<HashMap<Uuid, PersonCard>, CanonicalError> {
    let ids: Vec<Uuid> = page
        .iter()
        .flat_map(|i| i.candidates.iter().copied())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    persons_repo::person_cards(&state.db, ctx, &ids)
        .await
        .map_err(|e| internal(&e, "failed to read candidate cards"))
}

pub(super) fn evidence_client(state: &AppState) -> insight_clickhouse::Client {
    insight_clickhouse::Client::new(state.config.clickhouse_config())
}

fn evidence_reader(state: &AppState, ctx: &SecurityContext) -> ClickHouseEvidenceReader {
    ClickHouseEvidenceReader::new(evidence_client(state), ctx)
}

async fn read_evidence(
    state: &AppState,
    ctx: &SecurityContext,
) -> Result<EvidenceSnapshot, CanonicalError> {
    evidence_reader(state, ctx)
        .accounts()
        .await
        .map_err(|e| internal(&e, "failed to read connector evidence"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::review_queue::ItemKind;

    fn queued(kind: ItemKind, source: &str, account_id: &str) -> QueueItem {
        QueueItem {
            kind,
            account: SourceAccountKey {
                source_type: source.to_owned(),
                source_id: Uuid::from_u128(1),
                account_id: account_id.to_owned(),
            },
            email: None,
            username: None,
            description: review_queue::AccountDescription::default(),
            bound_to: None,
            candidates: Vec::new(),
        }
    }

    fn item(account_id: &str, outcome: &str) -> ItemResult {
        ItemResult {
            source: "src".to_owned(),
            source_id: Uuid::from_u128(1),
            account_id: account_id.to_owned(),
            outcome: outcome.to_owned(),
        }
    }

    #[test]
    fn a_correction_fails_only_when_every_written_row_was_refused() {
        for (case, outcomes, expected) in [
            (
                "all refused",
                vec![OUTCOME_REFUSED, OUTCOME_REFUSED],
                Outcome::Failure,
            ),
            (
                "refused and decided",
                vec![OUTCOME_REFUSED, OUTCOME_ALREADY_DECIDED],
                Outcome::Failure,
            ),
            (
                "one applied",
                vec![OUTCOME_APPLIED, OUTCOME_REFUSED],
                Outcome::Success,
            ),
            (
                "nothing to change",
                vec![OUTCOME_ALREADY_DECIDED],
                Outcome::Success,
            ),
        ] {
            let items: Vec<_> = outcomes.iter().map(|o| item("a-1", o)).collect();
            assert_eq!(correction_outcome(&items), expected, "{case}");
        }
    }

    #[test]
    fn correction_details_name_each_account_and_the_merge_source() {
        let source = Uuid::from_u128(7);
        let operation = Uuid::from_u128(9);
        let items = [item("a-1", OUTCOME_APPLIED), item("a-2", OUTCOME_REFUSED)];

        let merge = correction_details(&items, Some(operation), Some(source));
        assert_eq!(merge["source_person_id"], serde_json::json!(source));
        assert_eq!(merge["operation_id"], serde_json::json!(operation));
        assert_eq!(merge["applied"], 1);
        assert_eq!(merge["refused"], 1);
        assert_eq!(
            merge["accounts"],
            serde_json::json!([
                {"source": "src", "source_id": Uuid::from_u128(1), "account_id": "a-1", "outcome": OUTCOME_APPLIED},
                {"source": "src", "source_id": Uuid::from_u128(1), "account_id": "a-2", "outcome": OUTCOME_REFUSED},
            ])
        );

        let unjournalled = correction_details(&items, None, None);
        assert!(unjournalled.get("source_person_id").is_none());
        assert!(unjournalled["operation_id"].is_null());
        assert_eq!(unjournalled["accounts"].as_array().map(Vec::len), Some(2));
    }

    fn ids(items: &[QueueItem]) -> Vec<&str> {
        items
            .iter()
            .map(|i| i.account.account_id.as_str())
            .collect()
    }

    fn sample_queue() -> Vec<QueueItem> {
        vec![
            queued(ItemKind::BindingConflict, "gitlab", "x-1"),
            queued(ItemKind::BindingConflict, "gitlab", "x-2"),
            queued(ItemKind::Contested, "gitlab", "c-1"),
            queued(ItemKind::NoEvidence, "gitlab", "e-1"),
            queued(ItemKind::NoEvidence, "github", "e-2"),
        ]
    }

    #[test]
    fn the_queue_page_filters_before_the_limit() -> anyhow::Result<()> {
        let kinds = parse_kinds(Some("contested,no_evidence"))?;
        let gitlab = parse_sources(Some("gitlab"))?;
        let any = SourceSet::default();

        for (case, sources, kinds, limit, expected, expected_truncated) in [
            (
                "limit cuts the filtered list",
                &any,
                &kinds,
                2,
                vec!["c-1", "e-1"],
                true,
            ),
            (
                "limit above the filtered list",
                &any,
                &kinds,
                3,
                vec!["c-1", "e-1", "e-2"],
                false,
            ),
            (
                "source and kind together",
                &gitlab,
                &kinds,
                2,
                vec!["c-1", "e-1"],
                false,
            ),
            (
                "no kind param keeps every kind",
                &any,
                &KindFilter::Any,
                10,
                vec!["x-1", "x-2", "c-1", "e-1", "e-2"],
                false,
            ),
        ] {
            let (page, truncated) = queue_page(sample_queue(), sources, kinds, limit);

            assert_eq!(ids(&page), expected, "wrong page for: {case}");
            assert_eq!(truncated, expected_truncated, "wrong flag for: {case}");
        }
        Ok(())
    }

    #[test]
    fn kinds_requested_but_none_known_match_nothing() -> anyhow::Result<()> {
        let kinds = parse_kinds(Some("nope"))?;

        let (page, truncated) = queue_page(sample_queue(), &SourceSet::default(), &kinds, 10);

        assert!(page.is_empty());
        assert!(!truncated);
        Ok(())
    }

    #[test]
    fn the_kind_param_is_limited_to_twenty_entries_of_forty_characters() {
        let many = (0..21)
            .map(|i| format!("k{i}"))
            .collect::<Vec<_>>()
            .join(",");

        assert!(parse_kinds(Some(&"a".repeat(40))).is_ok());
        assert!(parse_kinds(Some(&"a".repeat(41))).is_err());
        assert!(parse_kinds(Some(&many)).is_err());
    }

    fn scope(needle: &str, sources: &str) -> anyhow::Result<String> {
        Ok(account_cursor_scope(
            needle,
            &SourceSet::parse(Some(sources))?,
        ))
    }

    fn account_cursor(tenant: Uuid, scope: &str) -> anyhow::Result<String> {
        Ok(listing::encode_cursor(
            tenant,
            scope,
            &AccountPageKey {
                order_label: "a@example.com".to_owned(),
                source: "gitlab".to_owned(),
                source_id: Uuid::from_u128(1).to_string(),
                account_id: "gl-1".to_owned(),
            },
        )?)
    }

    fn resumes(cursor: &str, tenant: Uuid, scope: &str) -> bool {
        matches!(
            account_resume_from(Some(cursor), tenant, scope),
            Ok(Some(_))
        )
    }

    #[test]
    fn an_account_cursor_resumes_only_under_the_source_set_it_was_issued_for() -> anyhow::Result<()>
    {
        let tenant = Uuid::from_u128(7);
        let cursor = account_cursor(tenant, &scope("", "gitlab")?)?;

        assert!(
            resumes(&cursor, tenant, &scope("", "gitlab, gitlab")?),
            "the same set should resume"
        );

        for (case, presented) in [
            ("another source", scope("", "github")?),
            ("no source", scope("", "")?),
            ("a wider set", scope("", "github,gitlab")?),
            ("another needle", scope("ann", "gitlab")?),
        ] {
            assert!(
                !resumes(&cursor, tenant, &presented),
                "should reject a cursor presented for: {case}"
            );
        }
        Ok(())
    }
}
