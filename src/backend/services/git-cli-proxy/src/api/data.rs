use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::engine::author_index::{self, AuthorChange, ChangesCursor, FeedQuery};
use crate::engine::index::{Merges, PageQuery};
use crate::engine::key::CacheKey;
use crate::engine::page::PageToken;
use crate::engine::read::{self, CappedRead, Page, authors, branches, commits, numstat, patches};
use crate::engine::runner::GitError;
use crate::engine::store::{Freshness, RepoGuard, StoreError};

use super::AppState;
use super::auth::TokenScope;
use super::error::ApiError;
use super::request::{
    BadRequest, Caller, Paging, RequestContext, ShaFilter, ValidatedQuery, clamp_page_size,
    clamp_patch_bytes, parse_sha_filter, required_param,
};

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Deserialize)]
pub struct CommitsQuery {
    repo: Option<String>,
    since: Option<String>,
    sha: Option<String>,
    page_size: Option<u32>,
    page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FileChangesQuery {
    repo: Option<String>,
    since: Option<String>,
    sha: Option<String>,
    page_size: Option<u32>,
    page_token: Option<String>,
    include_patch: Option<bool>,
    max_patch_bytes: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct BranchesQuery {
    repo: Option<String>,
    page_size: Option<u32>,
    page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AuthorsQuery {
    repo: Option<String>,
    since: Option<String>,
    page_size: Option<u32>,
    page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AuthorChangesQuery {
    changed_since: Option<String>,
    committed_since: Option<String>,
    page_size: Option<u32>,
    page_token: Option<String>,
}

/// One author whose record changed, workspace-wide.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuthorChangeRow {
    pub author_email: String,
    pub author_name: String,
    /// Proxy time of the author's most recent change; strictly increasing per
    /// tenant and source. The caller's cursor.
    pub changed_at: String,
    /// Proxy time the author was first observed.
    pub first_seen_at: String,
    /// Newest committer date among the author's indexed commits; never a
    /// cursor.
    pub last_committed_date: String,
    pub sample: AuthorSample,
}

/// The author's newest commit in a repository the caller may read — what a
/// consumer asks the vendor about.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuthorSample {
    /// The clone URL as the caller sent it when the repository was fetched.
    pub repo_url: String,
    pub sha: String,
}

impl From<AuthorChange> for AuthorChangeRow {
    fn from(change: AuthorChange) -> Self {
        Self {
            author_email: change.email,
            author_name: change.name,
            changed_at: author_index::format_stamp(change.changed_us),
            first_seen_at: author_index::format_stamp(change.first_seen_us),
            last_committed_date: change.last_committed,
            sample: AuthorSample {
                repo_url: change.sample_url,
                sha: change.sample_sha,
            },
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuthorChangesPage {
    pub items: Vec<AuthorChangeRow>,
    pub next_page_token: Option<String>,
}
impl toolkit::api::api_dto::ResponseApiDto for AuthorChangesPage {}

/// Concrete page wrappers, one per endpoint: `Page<T>` cannot be a schema
/// because the registry keys components on the type's own name, so every
/// instantiation would collide on one component.
#[derive(Debug, Serialize, ToSchema)]
pub struct CommitsPage {
    pub items: Vec<commits::CommitRow>,
    pub next_page_token: Option<String>,
}
impl toolkit::api::api_dto::ResponseApiDto for CommitsPage {}

#[derive(Debug, Serialize, ToSchema)]
pub struct FileChangesPage {
    pub items: Vec<FileChangeRow>,
    pub next_page_token: Option<String>,
}
impl toolkit::api::api_dto::ResponseApiDto for FileChangesPage {}

#[derive(Debug, Serialize, ToSchema)]
pub struct BranchesPage {
    pub items: Vec<branches::BranchRow>,
    pub next_page_token: Option<String>,
}
impl toolkit::api::api_dto::ResponseApiDto for BranchesPage {}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuthorsPage {
    pub items: Vec<authors::AuthorRow>,
    pub next_page_token: Option<String>,
}
impl toolkit::api::api_dto::ResponseApiDto for AuthorsPage {}

impl From<Page<commits::CommitRow>> for CommitsPage {
    fn from(page: Page<commits::CommitRow>) -> Self {
        Self {
            items: page.items,
            next_page_token: page.next_page_token,
        }
    }
}

impl From<Page<FileChangeRow>> for FileChangesPage {
    fn from(page: Page<FileChangeRow>) -> Self {
        Self {
            items: page.items,
            next_page_token: page.next_page_token,
        }
    }
}

impl From<Page<branches::BranchRow>> for BranchesPage {
    fn from(page: Page<branches::BranchRow>) -> Self {
        Self {
            items: page.items,
            next_page_token: page.next_page_token,
        }
    }
}

impl From<Page<authors::AuthorRow>> for AuthorsPage {
    fn from(page: Page<authors::AuthorRow>) -> Self {
        Self {
            items: page.items,
            next_page_token: page.next_page_token,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FileChangeRow {
    pub sha: String,
    pub committed_date: String,
    pub filename: String,
    pub previous_filename: Option<String>,
    #[schema(value_type = String)]
    pub status: &'static str,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub changes: Option<u64>,
    pub is_binary: bool,
    pub pre_image_oid: Option<String>,
    pub post_image_oid: Option<String>,
    pub patch: Option<String>,
    pub patch_truncated: bool,
}

pub async fn list_commits(
    Extension(state): Extension<Arc<AppState>>,
    Extension(scope): Extension<TokenScope>,
    headers: HeaderMap,
    ValidatedQuery(query): ValidatedQuery<CommitsQuery>,
) -> Result<Response, ApiError> {
    let repo = required_param(query.repo.as_deref(), "repo")?;
    let context = RequestContext::from_parts(&scope, &headers, repo, state.clone_url_policy())?;
    let paging = Paging::parse(query.page_token.as_deref(), query.page_size)?;
    let selected = parse_sha_filter(query.sha.as_deref())?;

    let (page, _slot) = read_snapshot(&state, &context, &paging, |guard: RepoGuard| {
        let (state, context, paging) = (&state, &context, &paging);
        let since = query.since.as_deref();
        let selected = selected.as_ref();
        Box::pin(async move {
            let runner = state.store.runner();
            let (keys, cursor, indexed_membership) = page_of_keys(
                state,
                &guard,
                context,
                paging,
                since,
                selected,
                Merges::Include,
            )
            .await?;

            let shas: Vec<String> = keys.iter().map(|key| key.sha.clone()).collect();
            let (window, _fetched) = tokio::try_join!(
                commits::headers_for(runner, guard.git_dir(), &shas, &context.creds),
                state
                    .store
                    .prefetch_window(&context.key, guard.git_dir(), &shas, &context.creds),
            )?;

            let (file_stats, ids, in_default) = tokio::try_join!(
                numstat::totals(runner, guard.git_dir(), &shas, &context.creds),
                commits::patch_ids(runner, guard.git_dir(), &shas, &context.creds),
                async {
                    match indexed_membership {
                        Some(membership) => Ok(membership),
                        None => {
                            commits::default_branch_membership(
                                runner,
                                guard.git_dir(),
                                &shas,
                                &context.creds,
                            )
                            .await
                        }
                    }
                },
            )?;

            let items = window
                .into_iter()
                .map(|header| {
                    let totals = file_stats.get(&header.sha).copied().unwrap_or_default();
                    commits::CommitRow {
                        is_merge: header.is_merge(),
                        changed_files: totals.changed_files,
                        additions: totals.additions,
                        deletions: totals.deletions,
                        is_in_default_branch: in_default.contains(&header.sha),
                        patch_id: ids.get(&header.sha).cloned(),
                        sha: header.sha,
                        message: header.message,
                        authored_date: header.authored_date,
                        committed_date: header.committed_date,
                        author_name: header.author_name,
                        author_email: header.author_email,
                        committer_name: header.committer_name,
                        committer_email: header.committer_email,
                        parent_hashes: header.parent_hashes,
                    }
                })
                .collect();

            Ok(Page {
                items,
                next_page_token: encode_cursor(cursor, &context.key, &guard),
            })
        })
    })
    .await?;

    json_page(CommitsPage::from(page)).await
}

pub async fn list_file_changes(
    Extension(state): Extension<Arc<AppState>>,
    Extension(scope): Extension<TokenScope>,
    headers: HeaderMap,
    ValidatedQuery(query): ValidatedQuery<FileChangesQuery>,
) -> Result<Response, ApiError> {
    let repo = required_param(query.repo.as_deref(), "repo")?;
    let context = RequestContext::from_parts(&scope, &headers, repo, state.clone_url_policy())?;
    let paging = Paging::parse(query.page_token.as_deref(), query.page_size)?;
    let selected = parse_sha_filter(query.sha.as_deref())?;
    let include_patch = query.include_patch.unwrap_or(true);
    let max_patch_bytes = clamp_patch_bytes(query.max_patch_bytes);

    let (page, _slot) = read_snapshot(&state, &context, &paging, |guard: RepoGuard| {
        let (state, context, paging) = (&state, &context, &paging);
        let since = query.since.as_deref();
        let selected = selected.as_ref();
        Box::pin(async move {
            let runner = state.store.runner();
            let (window, cursor, _membership) = page_of_keys(
                state,
                &guard,
                context,
                paging,
                since,
                selected,
                Merges::Exclude,
            )
            .await?;

            let shas: Vec<String> = window.iter().map(|key| key.sha.clone()).collect();
            state
                .store
                .prefetch_window(&context.key, guard.git_dir(), &shas, &context.creds)
                .await?;

            let (file_stats, mut texts) = tokio::try_join!(
                numstat::read(
                    runner,
                    guard.git_dir(),
                    &shas,
                    RowCaps::DEFAULT.max_rows,
                    &context.creds,
                ),
                async {
                    if include_patch {
                        patches::read(
                            runner,
                            guard.git_dir(),
                            &shas,
                            max_patch_bytes,
                            RowCaps::DEFAULT.max_patch_bytes,
                            &context.creds,
                        )
                        .await
                    } else {
                        Ok(CappedRead {
                            by_sha: HashMap::new(),
                            shas_read: shas.len(),
                        })
                    }
                },
            )?;

            let (items, early_cursor) = emit_file_changes(
                window,
                &file_stats.by_sha,
                &mut texts.by_sha,
                Reads {
                    numstat: file_stats.shas_read,
                    patches: texts.shas_read,
                },
                RowCaps::DEFAULT,
            );

            Ok(Page {
                items,
                next_page_token: encode_cursor(early_cursor.or(cursor), &context.key, &guard),
            })
        })
    })
    .await?;

    json_page(FileChangesPage::from(page)).await
}

#[derive(Debug, Clone, Copy)]
struct RowCaps {
    max_rows: usize,
    max_patch_bytes: usize,
}

impl RowCaps {
    const DEFAULT: Self = Self {
        max_rows: 20_000,
        max_patch_bytes: 64 * 1024 * 1024,
    };
}

#[derive(Debug, Clone, Copy)]
struct Reads {
    numstat: usize,
    patches: usize,
}

fn emit_file_changes(
    window: Vec<commits::CommitKey>,
    file_stats: &HashMap<String, Vec<numstat::FileStat>>,
    texts: &mut HashMap<String, patches::CommitPatches>,
    reads: Reads,
    caps: RowCaps,
) -> (Vec<FileChangeRow>, Option<(String, String)>) {
    let read_through = reads.numstat.min(reads.patches);
    let mut items: Vec<FileChangeRow> = Vec::new();
    let mut patch_bytes = 0usize;
    let mut last_complete: Option<(String, String)> = None;
    let mut stopped_early = false;

    for (position, header) in window.into_iter().enumerate() {
        let unread = position >= read_through;
        let files = file_stats.get(&header.sha).map_or(&[][..], Vec::as_slice);
        let rows = files.len();
        let bytes: usize = files
            .iter()
            .filter_map(|file| {
                texts
                    .get(&header.sha)
                    .and_then(|per_file| per_file.get(&file.filename))
                    .map(|patch| patch.text.len())
            })
            .sum();

        if !items.is_empty()
            && (unread
                || items.len() + rows > caps.max_rows
                || patch_bytes + bytes > caps.max_patch_bytes)
        {
            stopped_early = true;
            break;
        }

        let mut per_file = texts.remove(&header.sha).unwrap_or_default();
        for file in files {
            let patch = per_file.remove(&file.filename);
            items.push(FileChangeRow {
                sha: header.sha.clone(),
                committed_date: header.committed_date.clone(),
                filename: file.filename.clone(),
                previous_filename: file.previous_filename.clone(),
                status: file.status.as_str(),
                additions: file.additions,
                deletions: file.deletions,
                changes: file.additions.and_then(|a| file.deletions.map(|d| a + d)),
                is_binary: file.is_binary,
                pre_image_oid: file.pre_image_oid.clone(),
                post_image_oid: file.post_image_oid.clone(),
                patch_truncated: patch.as_ref().is_some_and(|p| p.truncated),
                patch: patch.map(|p| p.text),
            });
        }

        patch_bytes += bytes;
        last_complete = Some(header.cursor());
    }

    (items, stopped_early.then_some(last_complete).flatten())
}

pub async fn list_branches(
    Extension(state): Extension<Arc<AppState>>,
    Extension(scope): Extension<TokenScope>,
    headers: HeaderMap,
    ValidatedQuery(query): ValidatedQuery<BranchesQuery>,
) -> Result<Response, ApiError> {
    let repo = required_param(query.repo.as_deref(), "repo")?;
    let context = RequestContext::from_parts(&scope, &headers, repo, state.clone_url_policy())?;
    let paging = Paging::parse(query.page_token.as_deref(), query.page_size)?;

    let (page, _slot) = read_snapshot(&state, &context, &paging, |guard: RepoGuard| {
        let (state, context, paging) = (&state, &context, &paging);
        Box::pin(async move {
            let mut all =
                branches::read(state.store.runner(), guard.git_dir(), &context.creds).await?;
            all.sort_by(|a, b| a.name.cmp(&b.name));
            let (items, cursor) =
                read::slice_page(all, paging.token.as_ref(), paging.page_size, |row| {
                    (row.name.clone(), String::new())
                });

            Ok(Page {
                items,
                next_page_token: encode_cursor(cursor, &context.key, &guard),
            })
        })
    })
    .await?;

    json_page(BranchesPage::from(page)).await
}

pub async fn list_authors(
    Extension(state): Extension<Arc<AppState>>,
    Extension(scope): Extension<TokenScope>,
    headers: HeaderMap,
    ValidatedQuery(query): ValidatedQuery<AuthorsQuery>,
) -> Result<Response, ApiError> {
    let repo = required_param(query.repo.as_deref(), "repo")?;
    let context = RequestContext::from_parts(&scope, &headers, repo, state.clone_url_policy())?;
    let paging = Paging::parse(query.page_token.as_deref(), query.page_size)?;

    let (page, _slot) = read_snapshot(&state, &context, &paging, |guard: RepoGuard| {
        let (state, context, paging) = (&state, &context, &paging);
        let since = query.since.as_deref();
        Box::pin(async move {
            let all =
                authors::read(state.store.runner(), guard.git_dir(), &context.creds, since).await?;
            let (items, cursor) =
                read::slice_page(all, paging.token.as_ref(), paging.page_size, |row| {
                    (row.author_email.clone(), String::new())
                });

            Ok(Page {
                items,
                next_page_token: encode_cursor(cursor, &context.key, &guard),
            })
        })
    })
    .await?;

    json_page(AuthorsPage::from(page)).await
}

pub async fn list_author_changes(
    Extension(state): Extension<Arc<AppState>>,
    Extension(scope): Extension<TokenScope>,
    headers: HeaderMap,
    ValidatedQuery(query): ValidatedQuery<AuthorChangesQuery>,
) -> Result<Response, ApiError> {
    let caller = Caller::from_headers(&scope, &headers)?;
    let since_us = match query
        .changed_since
        .as_deref()
        .filter(|raw| !raw.trim().is_empty())
    {
        Some(raw) => Some(
            author_index::parse_instant_us(raw)
                .ok_or(BadRequest::MalformedInstant("changed_since"))?,
        ),
        None => None,
    };
    let committed_since_us = match query
        .committed_since
        .as_deref()
        .filter(|raw| !raw.trim().is_empty())
    {
        Some(raw) => Some(
            author_index::parse_instant_us(raw)
                .ok_or(BadRequest::MalformedInstant("committed_since"))?,
        ),
        None => None,
    };
    let cursor = match query.page_token.as_deref().filter(|raw| !raw.is_empty()) {
        Some(raw) => Some(ChangesCursor::decode(raw).map_err(|_| BadRequest::MalformedToken)?),
        None => None,
    };

    let page = state
        .store
        .authors()
        .changes(
            &caller.tenant_id,
            &caller.source_id,
            &caller.creds.fingerprint(),
            FeedQuery {
                since_us,
                committed_since_us,
                cursor: cursor.as_ref(),
                limit: clamp_page_size(query.page_size),
            },
        )
        .await;

    json_page(AuthorChangesPage {
        items: page.items.into_iter().map(AuthorChangeRow::from).collect(),
        next_page_token: page.next.as_ref().map(ChangesCursor::encode),
    })
    .await
}

async fn page_of_keys(
    state: &Arc<AppState>,
    guard: &RepoGuard,
    context: &RequestContext,
    paging: &Paging,
    since: Option<&str>,
    selected: Option<&ShaFilter>,
    merges: Merges,
) -> Result<
    (
        Vec<commits::CommitKey>,
        Option<(String, String)>,
        Option<HashSet<String>>,
    ),
    ApiError,
> {
    let query = PageQuery {
        since_epoch: since.and_then(commits::parse_instant),
        after: paging.token.clone(),
        page_size: paging.page_size,
        merges,
        sha_prefixes: selected.map(ShaFilter::prefixes),
    };
    let git_dir = guard.git_dir().to_path_buf();
    let generation = guard.generation();
    let index_query = query.clone();
    let indexed = tokio::task::spawn_blocking(move || {
        crate::engine::index::read_page(&git_dir, generation, &index_query)
    })
    .await
    .map_err(|e| ApiError::Store(StoreError::Io(std::io::Error::other(e))))?;

    match indexed {
        Ok(Some((rows, cursor))) => {
            let membership = crate::engine::index::membership_of(&rows);
            let keys = rows.into_iter().map(|row| row.key).collect();
            return Ok((keys, cursor, Some(membership)));
        }
        Ok(None) => {}
        Err(e) => {
            tracing::warn!(error = %e, "page index unreadable; falling back to the live walk");
        }
    }

    let all = commits::enumerate(state.store.runner(), guard.git_dir(), &context.creds).await?;
    let admitted: Vec<commits::CommitKey> =
        all.into_iter().filter(|key| query.admits(key)).collect();
    let (keys, cursor) = read::slice_page(
        admitted,
        paging.token.as_ref(),
        paging.page_size,
        commits::CommitKey::cursor,
    );
    Ok((keys, cursor, None))
}

// An origin that refuses explicitly requested objects (a GitLab fork-network
// object pool, for instance) serves the clone but not the blob prefetch that
// follows, and it does so on every retry.
async fn read_snapshot<'a, T, F>(
    state: &'a Arc<AppState>,
    context: &'a RequestContext,
    paging: &'a Paging,
    read: F,
) -> Result<(Page<T>, tokio::sync::OwnedSemaphorePermit), ApiError>
where
    F: Fn(RepoGuard) -> BoxFuture<'a, Result<Page<T>, ApiError>>,
{
    let guard = open(state, context, paging).await?;
    // INVARIANT: the permit spans the read AND the caller's serialization,
    // which is why it is returned alongside the page — a serialized patch
    // page holds the whole body in memory, so releasing the slot before
    // encoding would let bodies stack uncapped. The semaphore IS the cap on
    // concurrent page serves, and the pod's peak memory is that cap times
    // the heaviest window. Taken AFTER open, so a slot is never spent
    // waiting on a preparation.
    let slot = serve_slot(state).await?;
    let outcome = read(guard).await;
    check_for_drift(state, context);
    match outcome {
        Ok(page) => return Ok((page, slot)),
        Err(e) if !refuses_promisor_wants(&e) => return Err(e),
        Err(_) => {}
    }

    // SAFETY: no slot holder may await promotion's write lock, which a queued reader blocks.
    drop(slot);

    let generation = state
        .store
        .promote_to_full_clone(&context.key, &context.creds)
        .await?;
    if paging.token.is_some() {
        return Err(StoreError::SnapshotChanged {
            current: generation,
        }
        .into());
    }

    let guard = open(state, context, paging).await?;
    let slot = serve_slot(state).await?;
    let outcome = read(guard).await;
    check_for_drift(state, context);
    outcome.map(|page| (page, slot))
}

async fn serve_slot(state: &Arc<AppState>) -> Result<tokio::sync::OwnedSemaphorePermit, ApiError> {
    acquire_within(state.serves.clone(), crate::engine::store::PREPARATION_WAIT).await
}

async fn acquire_within(
    serves: Arc<tokio::sync::Semaphore>,
    budget: Duration,
) -> Result<tokio::sync::OwnedSemaphorePermit, ApiError> {
    match tokio::time::timeout(budget, serves.acquire_owned()).await {
        Ok(Ok(permit)) => Ok(permit),
        Ok(Err(e)) => Err(ApiError::Internal(format!("serve semaphore closed: {e}"))),
        Err(_) => Err(ApiError::ServeSaturated),
    }
}

// INVARIANT: call only after the reader's guard is dropped, or the purge finds the entry busy.
fn check_for_drift(state: &Arc<AppState>, context: &RequestContext) {
    let store = Arc::clone(&state.store);
    let key = context.key.clone();
    tokio::spawn(async move { store.purge_if_drifted(&key).await });
}

fn refuses_promisor_wants(error: &ApiError) -> bool {
    matches!(
        error,
        ApiError::Git(GitError::PromisorRefused) | ApiError::Store(StoreError::PromisorRefused)
    )
}

async fn open(
    state: &Arc<AppState>,
    context: &RequestContext,
    paging: &Paging,
) -> Result<RepoGuard, ApiError> {
    let freshness = match paging.token.as_ref() {
        Some(token) => {
            if !token.binds_to(&context.key) {
                return Err(BadRequest::MalformedToken.into());
            }
            Freshness::Pinned {
                generation: token.generation,
                incarnation: token.incarnation.clone(),
            }
        }
        None => Freshness::Refresh {
            max_staleness: context.max_staleness.unwrap_or(Duration::from_secs(
                state.config.default_max_staleness_seconds,
            )),
        },
    };
    let guard = state
        .store
        .open_with_size_hint(&context.key, &context.creds, freshness, context.size_hint)
        .await?;
    Ok(guard)
}

async fn json_page<T>(page: T) -> Result<Response, ApiError>
where
    T: Serialize + Send + 'static,
{
    let body = tokio::task::spawn_blocking(move || serde_json::to_vec(&page))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let length = body.len();
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_owned()),
            (header::CONTENT_LENGTH, length.to_string()),
        ],
        body,
    )
        .into_response())
}

fn encode_cursor(
    cursor: Option<(String, String)>,
    key: &CacheKey,
    guard: &RepoGuard,
) -> Option<String> {
    cursor.map(|(primary, secondary)| {
        PageToken {
            entry: PageToken::binding_for(key),
            generation: guard.generation(),
            incarnation: guard.incarnation().to_owned(),
            primary,
            secondary,
        }
        .encode()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::read::numstat::{FileStat, FileStatus};
    use crate::engine::read::patches::Patch;

    #[tokio::test]
    async fn a_serve_holds_its_slot_until_the_caller_is_done_with_the_page() {
        let fixture = crate::engine::store::tests::fixture("api-serve-slot");
        let state = Arc::new(AppState {
            store: Arc::clone(&fixture.store),
            config: crate::config::GearConfig {
                bind_addr: "127.0.0.1:0".to_owned(),
                data_dir: fixture.root.display().to_string(),
                disk_budget_bytes: 1_000_000_000,
                max_repo_bytes: 500_000_000,
                default_max_staleness_seconds: 300,
                heavy_ops_concurrency: 2,
                serve_concurrency: 1,
                proxy_token: "t0ken".to_owned(),
                ca_cert_path: String::new(),
                allow_file_repos: true,
                allowed_repo_hosts: Vec::new(),
            },
            serves: Arc::new(tokio::sync::Semaphore::new(1)),
        });
        let context = RequestContext {
            key: crate::engine::store::tests::key(&fixture),
            creds: crate::engine::store::tests::creds(),
            max_staleness: None,
            size_hint: None,
        };
        let Ok(paging) = Paging::parse(None, None) else {
            panic!("default paging must parse")
        };

        let served = read_snapshot(&state, &context, &paging, |guard: RepoGuard| {
            Box::pin(async move {
                Ok(Page {
                    items: vec![guard.generation()],
                    next_page_token: None,
                })
            })
        })
        .await;
        let (page, slot) = match served {
            Ok(served) => served,
            Err(e) => panic!("a fixture repository must serve a page: {e}"),
        };

        assert_eq!(
            page.items,
            vec![1],
            "the clone's first generation is served"
        );
        assert_eq!(
            state.serves.available_permits(),
            0,
            "the slot stays taken while the page is alive"
        );

        drop(slot);
        assert_eq!(
            state.serves.available_permits(),
            1,
            "and returns once the caller is done with the page"
        );
    }

    #[tokio::test]
    async fn a_promoting_serve_does_not_hold_the_slot_its_writer_waits_behind() {
        let fixture = crate::engine::store::tests::fixture("api-promote-slot");
        let state = Arc::new(AppState {
            store: Arc::clone(&fixture.store),
            config: crate::config::GearConfig {
                bind_addr: "127.0.0.1:0".to_owned(),
                data_dir: fixture.root.display().to_string(),
                disk_budget_bytes: 1_000_000_000,
                max_repo_bytes: 500_000_000,
                default_max_staleness_seconds: 300,
                heavy_ops_concurrency: 2,
                serve_concurrency: 1,
                proxy_token: "t0ken".to_owned(),
                ca_cert_path: String::new(),
                allow_file_repos: true,
                allowed_repo_hosts: Vec::new(),
            },
            serves: Arc::new(tokio::sync::Semaphore::new(1)),
        });
        let context = RequestContext {
            key: crate::engine::store::tests::key(&fixture),
            creds: crate::engine::store::tests::creds(),
            max_staleness: None,
            size_hint: None,
        };
        let Ok(paging) = Paging::parse(None, None) else {
            panic!("default paging must parse")
        };

        match open(&state, &context, &paging).await {
            Ok(guard) => drop(guard),
            Err(e) => panic!("the fixture must open: {e}"),
        }
        let reader = match open(&state, &context, &paging).await {
            Ok(guard) => guard,
            Err(e) => panic!("the fixture must open: {e}"),
        };

        let raced = tokio::time::timeout(Duration::from_secs(30), async {
            tokio::join!(
                read_snapshot(&state, &context, &paging, |_guard: RepoGuard| {
                    Box::pin(async {
                        Err::<Page<u64>, ApiError>(ApiError::Git(GitError::PromisorRefused))
                    })
                }),
                async {
                    let slot = serve_slot(&state).await;
                    drop(reader);
                    slot.is_ok()
                }
            )
        })
        .await;

        let Ok((_, queued_serve_got_a_slot)) = raced else {
            panic!("the promoting serve and the queued serve deadlocked")
        };
        assert!(
            queued_serve_got_a_slot,
            "the queued serve must get the slot the promoter released"
        );
    }

    #[tokio::test]
    async fn a_page_declares_its_own_length() {
        let page = BranchesPage {
            items: vec![branches::BranchRow {
                name: "main".to_owned(),
                head_sha: "0".repeat(40),
                head_committed_date: "2026-08-01T10:00:00+00:00".to_owned(),
                is_default: true,
            }],
            next_page_token: None,
        };
        let Ok(response) = json_page(page).await else {
            panic!("a page must serialize")
        };

        let declared: usize = match response.headers().get(header::CONTENT_LENGTH) {
            Some(value) => match value.to_str().ok().and_then(|v| v.parse().ok()) {
                Some(parsed) => parsed,
                None => panic!("content-length must be a number: {value:?}"),
            },
            None => panic!("a page must declare its length"),
        };
        let Ok(body) = axum::body::to_bytes(response.into_body(), usize::MAX).await else {
            panic!("body must be readable")
        };
        assert_eq!(declared, body.len(), "the declared length must be the body");
    }

    fn header(sha: &str, date: &str) -> commits::CommitKey {
        commits::CommitKey {
            sha: sha.to_owned(),
            ordinal: commits::Ordinal::of(date),
            committed_date: date.to_owned(),
            parent_count: 1,
        }
    }

    fn stat(name: &str) -> FileStat {
        FileStat {
            filename: name.to_owned(),
            previous_filename: None,
            status: FileStatus::Modified,
            additions: Some(1),
            deletions: Some(1),
            is_binary: false,
            pre_image_oid: None,
            post_image_oid: None,
        }
    }

    const ALL_READ: Reads = Reads {
        numstat: usize::MAX,
        patches: usize::MAX,
    };

    type Scenario = (
        Vec<commits::CommitKey>,
        HashMap<String, Vec<FileStat>>,
        HashMap<String, patches::CommitPatches>,
    );

    fn scenario(count: usize, files_each: usize, patch_bytes: usize) -> Scenario {
        let mut window = Vec::new();
        let mut stats = HashMap::new();
        let mut texts: HashMap<String, patches::CommitPatches> = HashMap::new();

        for c in 0..count {
            let sha = format!("sha{c:04}");
            window.push(header(&sha, &format!("2026-08-{:02}T00:00:00Z", c + 1)));

            let files: Vec<FileStat> = (0..files_each).map(|f| stat(&format!("f{f}"))).collect();
            let per_file: patches::CommitPatches = files
                .iter()
                .map(|file| {
                    (
                        file.filename.clone(),
                        Patch {
                            text: "x".repeat(patch_bytes),
                            truncated: false,
                        },
                    )
                })
                .collect();

            stats.insert(sha.clone(), files);
            texts.insert(sha, per_file);
        }
        (window, stats, texts)
    }

    #[test]
    fn an_early_cursor_does_not_skip_the_commit_that_follows_it() {
        let early = header("sha0000", "2026-08-01T10:00:00+02:00");
        let next = header("sha0001", "2026-08-01T09:00:00+00:00");
        let mut stats = HashMap::new();
        let mut texts: HashMap<String, patches::CommitPatches> = HashMap::new();
        for key in [&early, &next] {
            let file = stat("f0");
            let per_file: patches::CommitPatches = std::iter::once((
                file.filename.clone(),
                Patch {
                    text: "x".repeat(100),
                    truncated: false,
                },
            ))
            .collect();
            stats.insert(key.sha.clone(), vec![file]);
            texts.insert(key.sha.clone(), per_file);
        }

        let caps = RowCaps {
            max_rows: usize::MAX,
            max_patch_bytes: 150,
        };
        let (rows, cursor) = emit_file_changes(
            vec![early, next.clone()],
            &stats,
            &mut texts.clone(),
            ALL_READ,
            caps,
        );
        assert_eq!(rows.len(), 1, "only the first commit fits");
        let Some((primary, secondary)) = cursor else {
            panic!("a page stopped early must carry a cursor")
        };

        let token = PageToken {
            entry: "e".to_owned(),
            generation: 1,
            incarnation: "i".to_owned(),
            primary,
            secondary,
        };
        assert!(
            token.precedes(next.ordinal.as_str(), &next.sha),
            "the very next commit must still be reachable from the cursor"
        );
    }

    #[test]
    fn an_unbounded_page_keeps_every_row_and_no_early_cursor() {
        let (window, stats, texts) = scenario(3, 2, 4);
        let (rows, cursor) = emit_file_changes(
            window,
            &stats,
            &mut texts.clone(),
            ALL_READ,
            RowCaps::DEFAULT,
        );

        assert_eq!(rows.len(), 6);
        assert_eq!(cursor, None, "nothing was withheld, so nothing to resume");
    }

    #[test]
    fn stops_at_a_commit_boundary_when_the_row_cap_is_hit() {
        let (window, stats, texts) = scenario(10, 3, 1);
        let caps = RowCaps {
            max_rows: 7,
            max_patch_bytes: usize::MAX,
        };
        let (rows, cursor) = emit_file_changes(window, &stats, &mut texts.clone(), ALL_READ, caps);

        assert_eq!(rows.len(), 6, "two whole commits fit, the third would not");
        assert_eq!(
            cursor.map(|(_, sha)| sha),
            Some("sha0001".to_owned()),
            "the cursor names the last commit emitted in full"
        );
    }

    #[test]
    fn stops_at_a_commit_boundary_when_the_patch_byte_cap_is_hit() {
        let (window, stats, texts) = scenario(10, 1, 100);
        let caps = RowCaps {
            max_rows: usize::MAX,
            max_patch_bytes: 250,
        };
        let (rows, cursor) = emit_file_changes(window, &stats, &mut texts.clone(), ALL_READ, caps);

        assert_eq!(
            rows.len(),
            2,
            "two commits of 100 bytes fit, a third does not"
        );
        assert_eq!(cursor.map(|(_, sha)| sha), Some("sha0001".to_owned()));
    }

    #[test]
    fn no_commit_is_ever_half_emitted() {
        let (window, stats, texts) = scenario(10, 3, 10);
        let caps = RowCaps {
            max_rows: 8,
            max_patch_bytes: 95,
        };
        let (rows, _) = emit_file_changes(window, &stats, &mut texts.clone(), ALL_READ, caps);

        let mut per_sha: HashMap<&str, usize> = HashMap::new();
        for row in &rows {
            *per_sha.entry(row.sha.as_str()).or_default() += 1;
        }
        for (sha, count) in per_sha {
            assert_eq!(count, 3, "commit {sha} was emitted partially");
        }
    }

    #[test]
    fn a_single_oversized_commit_is_emitted_whole_so_the_walk_can_advance() {
        let (window, stats, texts) = scenario(2, 50, 1000);
        let caps = RowCaps {
            max_rows: 1,
            max_patch_bytes: 1,
        };
        let (rows, cursor) = emit_file_changes(window, &stats, &mut texts.clone(), ALL_READ, caps);

        assert_eq!(
            rows.len(),
            50,
            "the first commit must be served over budget, or it can never be passed"
        );
        assert_eq!(
            cursor.map(|(_, sha)| sha),
            Some("sha0000".to_owned()),
            "and the caller must be told where to resume"
        );
    }

    #[test]
    fn a_commit_the_numstat_read_never_reached_ends_the_page_before_it() {
        let (window, mut stats, texts) = scenario(4, 2, 1);
        stats.remove("sha0002");
        stats.remove("sha0003");
        let caps = RowCaps {
            max_rows: 4,
            max_patch_bytes: usize::MAX,
        };
        let reads = Reads {
            numstat: 2,
            patches: usize::MAX,
        };
        let (rows, cursor) = emit_file_changes(window, &stats, &mut texts.clone(), reads, caps);

        assert_eq!(rows.len(), 4, "exactly the cap was read and emitted");
        assert_eq!(
            cursor.map(|(_, sha)| sha),
            Some("sha0001".to_owned()),
            "the next page must resume at the first unread commit, not past it"
        );
    }

    #[test]
    fn a_commit_whose_patch_text_was_never_read_ends_the_page_before_it() {
        let (window, stats, mut texts) = scenario(3, 1, 1);
        texts.remove("sha0002");
        let reads = Reads {
            numstat: 3,
            patches: 2,
        };
        let (rows, cursor) =
            emit_file_changes(window, &stats, &mut texts.clone(), reads, RowCaps::DEFAULT);

        assert_eq!(rows.len(), 2);
        assert_eq!(cursor.map(|(_, sha)| sha), Some("sha0001".to_owned()));
    }

    #[test]
    fn an_empty_commit_inside_a_page_does_not_end_it() {
        let (window, mut stats, mut texts) = scenario(3, 2, 1);
        stats.insert("sha0001".to_owned(), Vec::new());
        texts.insert("sha0001".to_owned(), patches::CommitPatches::default());
        let (rows, cursor) = emit_file_changes(
            window,
            &stats,
            &mut texts.clone(),
            ALL_READ,
            RowCaps::DEFAULT,
        );

        assert_eq!(rows.len(), 4, "both non-empty commits are served");
        assert_eq!(cursor, None, "nothing was withheld");
    }

    #[test]
    fn without_patch_text_every_read_commit_is_served() {
        let (window, stats, _) = scenario(3, 2, 1);
        let (rows, cursor) = emit_file_changes(
            window,
            &stats,
            &mut HashMap::new(),
            ALL_READ,
            RowCaps::DEFAULT,
        );

        assert_eq!(rows.len(), 6);
        assert_eq!(cursor, None);
    }

    #[test]
    fn an_empty_window_emits_nothing() {
        let (rows, cursor) = emit_file_changes(
            Vec::new(),
            &HashMap::new(),
            &mut HashMap::new(),
            ALL_READ,
            RowCaps::DEFAULT,
        );
        assert!(rows.is_empty());
        assert_eq!(cursor, None);
    }

    #[tokio::test]
    async fn a_serve_waits_for_a_slot_and_gets_one_when_it_frees() {
        let serves = Arc::new(tokio::sync::Semaphore::new(1));
        let held = match serves.clone().try_acquire_owned() {
            Ok(p) => p,
            Err(e) => panic!("stage: {e}"),
        };

        let waiter = tokio::spawn(acquire_within(serves, Duration::from_secs(5)));
        tokio::task::yield_now().await;
        drop(held);
        match waiter.await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => panic!("a freed slot must be handed to the waiter: {e}"),
            Err(e) => panic!("waiter died: {e}"),
        }
    }

    #[tokio::test]
    async fn a_saturated_pod_answers_429_rather_than_holding_forever() {
        let serves = Arc::new(tokio::sync::Semaphore::new(1));
        let _held = match serves.clone().try_acquire_owned() {
            Ok(p) => p,
            Err(e) => panic!("stage: {e}"),
        };

        match acquire_within(serves, Duration::from_millis(20)).await {
            Err(ApiError::ServeSaturated) => {}
            Err(e) => panic!("expected ServeSaturated, got {e}"),
            Ok(_) => panic!("no slot exists; the wait must expire"),
        }
    }
}
