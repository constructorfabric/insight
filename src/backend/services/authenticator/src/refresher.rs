use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use insight_audit::{Action, Actor, Event, Outcome, Target};
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::api::AppState;
use crate::oidc::{IDP_HTTP_TIMEOUT_SECS, RefreshOutcome};
use crate::session::SessionManager;

const LEADER_KEY: &str = "{asm}:leader:idp_refresher";
const SESSION_LOCK_TTL_MS: u64 = 30_000;
const LOCK_HOLD_BUDGET_MS: u64 = SESSION_LOCK_TTL_MS - 5_000;
const STORE_RETRY_ATTEMPTS: u32 = 6;
const STORE_ATTEMPT_TIMEOUT_MS: u64 = 1_000;
const STORE_FIRST_BACKOFF_MS: u64 = 200;
const SEND_BY_SLACK_MS: u64 = 500;
const ROTATION_WINDOW_MS: u64 =
    IDP_HTTP_TIMEOUT_SECS * 1_000 + slowest_persist_ms() + SEND_BY_SLACK_MS;
const BACKOFF_BASE_SECONDS: u64 = 15;
const BACKOFF_MAX_SECONDS: u64 = 300;
const BATCH_LIMIT: usize = 512;

const _: () = assert!(
    ROTATION_WINDOW_MS < LOCK_HOLD_BUDGET_MS,
    "the lock budget must outlast the slowest token call plus every store retry"
);

const fn store_backoff_ms(attempt: u32) -> u64 {
    STORE_FIRST_BACKOFF_MS << attempt
}

const fn slowest_persist_ms() -> u64 {
    let mut total = 0;
    let mut attempt = 0;
    while attempt < STORE_RETRY_ATTEMPTS {
        total += STORE_ATTEMPT_TIMEOUT_MS;
        if attempt + 1 < STORE_RETRY_ATTEMPTS {
            total += store_backoff_ms(attempt);
        }
        attempt += 1;
    }
    total
}

fn token_send_by(lock_deadline: Instant) -> Instant {
    lock_deadline - Duration::from_millis(ROTATION_WINDOW_MS)
}

struct Metrics {
    refresh_total: Counter<u64>,
    invalid_grant_total: Counter<u64>,
    consecutive_failures: Arc<AtomicU64>,
}

impl Metrics {
    fn new() -> Self {
        let meter = opentelemetry::global::meter("authenticator.idp_refresher");
        let consecutive_failures = Arc::new(AtomicU64::new(0));
        let gauge_state = consecutive_failures.clone();
        meter
            .u64_observable_gauge("idp_refresh_consecutive_failures")
            .with_description(
                "Consecutive transient IdP refresh failures (rises before a mass logout)",
            )
            .with_callback(move |observer| {
                observer.observe(gauge_state.load(Ordering::Relaxed), &[]);
            })
            .build();
        Self {
            refresh_total: meter
                .u64_counter("idp_refresh_total")
                .with_description("IdP background refresh outcomes")
                .build(),
            invalid_grant_total: meter
                .u64_counter("idp_refresh_invalid_grant_total")
                .with_description("Definitive IdP refusals (each kills the owning session)")
                .build(),
            consecutive_failures,
        }
    }

    fn record(&self, result: &'static str) {
        self.refresh_total
            .add(1, &[KeyValue::new("result", result)]);
        match result {
            "transient" => {
                self.consecutive_failures.fetch_add(1, Ordering::Relaxed);
            }
            _ => self.consecutive_failures.store(0, Ordering::Relaxed),
        }
        if result == "invalid_grant" {
            self.invalid_grant_total.add(1, &[]);
        }
    }
}

pub fn spawn(state: Arc<AppState>, cancel: CancellationToken) {
    if !state.cfg.idp.refresh_enabled {
        tracing::info!("idp refresher disabled by config (idp.refresh_enabled=false)");
        return;
    }
    tokio::spawn(run(state, cancel));
}

async fn run(state: Arc<AppState>, cancel: CancellationToken) {
    let tick = Duration::from_secs(state.cfg.idp.refresher_tick_seconds.max(1));
    let holder = uuid::Uuid::now_v7().to_string();
    let semaphore = Arc::new(Semaphore::new(
        usize::try_from(state.cfg.idp.refresh_concurrency.max(1)).unwrap_or(128),
    ));
    let metrics = Arc::new(Metrics::new());
    tracing::info!(
        tick_seconds = tick.as_secs(),
        concurrency = state.cfg.idp.refresh_concurrency,
        "idp refresher started (leader-elected)"
    );

    loop {
        tokio::select! {
            () = cancel.cancelled() => {
                tracing::info!("idp refresher stopping");
                return;
            }
            () = tokio::time::sleep(tick) => {}
        }

        let lease_ms = u64::try_from(tick.as_millis()).unwrap_or(5_000) * 3;
        let lead = state.sessions.try_lead(LEADER_KEY, &holder, lease_ms).await;
        match lead {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                tracing::warn!(error = %e, "idp refresher: leader election failed (skipping pass)");
                continue;
            }
        }

        let now = now_secs();
        let due = match state.sessions.due_refresh_sessions(now, BATCH_LIMIT).await {
            Ok(due) => due,
            Err(e) => {
                tracing::warn!(error = %e, "idp refresher: schedule read failed");
                continue;
            }
        };
        for session_id in due {
            let Ok(permit) = semaphore.clone().acquire_owned().await else {
                return;
            };
            let state = state.clone();
            let metrics = metrics.clone();
            tokio::spawn(async move {
                let _permit = permit;
                refresh_one(&state, &metrics, &session_id).await;
            });
        }
    }
}

async fn refresh_one(state: &Arc<AppState>, metrics: &Metrics, session_id: &str) {
    let sessions = &state.sessions;
    let lock_requested_at = Instant::now();
    let owner_token = match sessions
        .lock_session_refresh(session_id, SESSION_LOCK_TTL_MS)
        .await
    {
        Ok(Some(token)) => token,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(error = %e, session_id, "refresh lock failed");
            return;
        }
    };

    let lock_deadline = lock_requested_at + Duration::from_millis(LOCK_HOLD_BUDGET_MS);
    match tokio::time::timeout_at(
        lock_deadline,
        do_refresh(state, metrics, session_id, token_send_by(lock_deadline)),
    )
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, session_id, "idp refresh: store error"),
        Err(_) => tracing::error!(
            session_id,
            budget_ms = LOCK_HOLD_BUDGET_MS,
            "idp refresh exceeded the lock budget; aborting so the lock is not outlived"
        ),
    }
    if let Err(e) = sessions
        .unlock_session_refresh(session_id, &owner_token)
        .await
    {
        tracing::debug!(error = %e, session_id, "refresh unlock failed (lock TTL covers it)");
    }
}

async fn do_refresh(
    state: &Arc<AppState>,
    metrics: &Metrics,
    session_id: &str,
    send_by: Instant,
) -> anyhow::Result<()> {
    let sessions: &SessionManager = &state.sessions;
    let now = now_secs();

    let Some(record) = sessions.load_session(session_id).await? else {
        sessions.unschedule_refresh(session_id).await?;
        return Ok(());
    };
    if record.has_expired(now) {
        sessions.unschedule_refresh(session_id).await?;
        return Ok(());
    }
    let Some(refresh_token) = record.idp_refresh_token.as_deref() else {
        sessions.unschedule_refresh(session_id).await?;
        return Ok(());
    };

    let Some(oidc) = state.oidc.for_stored_issuer(&record.idp_iss) else {
        metrics.record("transient");
        if let Some((failures, retry_at)) = back_off(sessions, session_id, now).await? {
            tracing::warn!(
                session_id,
                issuer = %record.idp_iss,
                failures,
                retry_at,
                "idp refresh: session issuer not in the configured map; backing off (never revoking)"
            );
        }
        return Ok(());
    };

    match oidc.refresh_grant(refresh_token, send_by).await {
        RefreshOutcome::Refreshed {
            new_refresh_token,
            expires_in,
        } => {
            metrics.record("ok");
            let access_expires_at = expires_in.map(|ttl| now + ttl);
            let next_due = next_due_at(
                now,
                expires_in,
                state.cfg.idp.refresh_safety_margin_seconds,
                state.cfg.idp.refresh_due_jitter_seconds,
            );
            let persisted = persist_rotated_grant_with_retry(session_id, || {
                sessions.store_idp_refresh(
                    session_id,
                    new_refresh_token.as_deref(),
                    access_expires_at,
                    next_due,
                )
            })
            .await;
            match persisted {
                Persisted::Stored => tracing::debug!(session_id, next_due, "idp refresh ok"),
                Persisted::SessionGone => {
                    sessions.unschedule_refresh(session_id).await.ok();
                }
                Persisted::Lost => {}
            }
        }
        RefreshOutcome::InvalidGrant(detail) => {
            metrics.record("invalid_grant");
            sessions.revoke_session(session_id).await?;
            tracing::warn!(
                target: "audit",
                event = "idp_refresh_invalid_grant",
                session_id,
                person_id = %record.person_id,
                detail = %detail,
                "IdP refused the refresh grant definitively: session revoked"
            );
            state.audit.emit_for(&record.tenant_id, |tenant| {
                Event::new(
                    tenant,
                    Action::IdpRefreshInvalidGrant,
                    Outcome::Success,
                    Actor::person(&record.person_id),
                    Target::new("session", session_id),
                )
                .impersonator(record.audit_impersonator())
                .details(serde_json::json!({ "detail": detail }))
            });
        }
        RefreshOutcome::Transient(detail) => {
            metrics.record("transient");
            if let Some((failures, retry_at)) = back_off(sessions, session_id, now).await? {
                tracing::warn!(
                    session_id,
                    failures,
                    retry_at,
                    detail = %detail,
                    "idp refresh transient failure: backing off (never revoking)"
                );
            }
        }
    }
    Ok(())
}

async fn back_off(
    sessions: &SessionManager,
    session_id: &str,
    now: u64,
) -> anyhow::Result<Option<(u64, u64)>> {
    let Some(failures) = sessions.bump_refresh_failures(session_id).await? else {
        return Ok(None);
    };
    let retry_at = now + backoff_seconds(failures);
    sessions.reschedule_refresh(session_id, retry_at).await?;
    Ok(Some((failures, retry_at)))
}

#[derive(Debug, PartialEq, Eq)]
enum Persisted {
    Stored,
    SessionGone,
    Lost,
}

async fn persist_rotated_grant_with_retry<F, Fut>(session_id: &str, mut store: F) -> Persisted
where
    F: FnMut() -> Fut,
    Fut: Future<Output = anyhow::Result<bool>>,
{
    for attempt in 0..STORE_RETRY_ATTEMPTS {
        let answer = tokio::time::timeout(Duration::from_millis(STORE_ATTEMPT_TIMEOUT_MS), store())
            .await
            .unwrap_or_else(|_| {
                Err(anyhow::anyhow!(
                    "no answer within {STORE_ATTEMPT_TIMEOUT_MS} ms"
                ))
            });
        match answer {
            Ok(true) => return Persisted::Stored,
            Ok(false) => return Persisted::SessionGone,
            Err(e) if attempt == STORE_RETRY_ATTEMPTS - 1 => {
                tracing::error!(error = %e, session_id, "idp refresh: store failed after retries — the rotated token is lost, session will be logged out on the next attempt");
            }
            Err(e) => {
                let backoff_ms = store_backoff_ms(attempt);
                tracing::warn!(error = %e, session_id, attempt, backoff_ms, "idp refresh store failed, retrying");
                tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            }
        }
    }
    Persisted::Lost
}

fn next_due_at(now: u64, expires_in: Option<u64>, margin: u64, jitter_window: u64) -> u64 {
    let base = match expires_in {
        Some(ttl) => now + ttl.saturating_sub(margin),
        None => now + margin.max(60),
    };
    let floor = now + (margin / 2).max(5);
    base.max(floor).saturating_add_signed(jitter(jitter_window))
}

fn backoff_seconds(failures: u64) -> u64 {
    #[allow(clippy::cast_possible_truncation)]
    let shift = failures.min(8) as u32;
    let base = (BACKOFF_BASE_SECONDS << shift).min(BACKOFF_MAX_SECONDS);
    base.saturating_add_signed(jitter(base / 4))
}

fn jitter(window: u64) -> i64 {
    if window == 0 {
        return 0;
    }
    let w = i64::try_from(window).unwrap_or(0);
    rand::RngExt::random_range(&mut rand::rng(), -w..=w)
}

fn now_secs() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_due_lands_margin_before_expiry_with_jitter() {
        for _ in 0..100 {
            let due = next_due_at(1_000, Some(600), 60, 30);
            assert!((1_510..=1_570).contains(&due), "{due}");
        }
    }

    #[test]
    fn unknown_lifetime_rechecks_after_one_margin() {
        let due = next_due_at(1_000, None, 60, 0);
        assert_eq!(due, 1_060);
    }

    #[tokio::test(start_paused = true)]
    async fn a_rotated_grant_is_retried_until_stored_or_the_session_is_gone() {
        let failing_store = || Err(anyhow::anyhow!("store unavailable"));
        let always_failing: Vec<anyhow::Result<bool>> =
            (0..STORE_RETRY_ATTEMPTS).map(|_| failing_store()).collect();
        for (case, answers, expected, attempts) in [
            ("first write lands", vec![Ok(true)], Persisted::Stored, 1),
            (
                "revoked session",
                vec![Ok(false)],
                Persisted::SessionGone,
                1,
            ),
            (
                "store blip ridden out",
                vec![failing_store(), failing_store(), Ok(true)],
                Persisted::Stored,
                3,
            ),
            (
                "store never back",
                always_failing,
                Persisted::Lost,
                STORE_RETRY_ATTEMPTS,
            ),
        ] {
            let mut answers: std::collections::VecDeque<anyhow::Result<bool>> = answers.into();
            let mut calls = 0u32;

            let persisted = persist_rotated_grant_with_retry("s-1", || {
                calls += 1;
                std::future::ready(answers.pop_front().unwrap_or(Ok(true)))
            })
            .await;

            assert_eq!(persisted, expected, "{case}");
            assert_eq!(calls, attempts, "store attempts for: {case}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_grant_rotated_by_the_slowest_token_call_is_stored_before_the_lock_budget_runs_out() {
        for (case, failed_attempt_hangs) in [
            ("store refuses every write but the last", false),
            ("store never answers any write but the last", true),
        ] {
            let lock_deadline = Instant::now() + Duration::from_millis(LOCK_HOLD_BUDGET_MS);
            let mut calls = 0u32;
            let refresh = async {
                tokio::time::sleep_until(token_send_by(lock_deadline)).await;
                tokio::time::sleep(Duration::from_secs(IDP_HTTP_TIMEOUT_SECS)).await;
                persist_rotated_grant_with_retry("s-1", || {
                    calls += 1;
                    let last = calls == STORE_RETRY_ATTEMPTS;
                    async move {
                        if failed_attempt_hangs && !last {
                            std::future::pending::<()>().await;
                        }
                        if last {
                            Ok(true)
                        } else {
                            Err(anyhow::anyhow!("store unavailable"))
                        }
                    }
                })
                .await
            };

            let persisted = tokio::time::timeout_at(lock_deadline, refresh).await;

            assert_eq!(
                persisted.ok(),
                Some(Persisted::Stored),
                "the lock budget cut the rotated grant's store short: {case}"
            );
        }
    }

    #[test]
    fn backoff_grows_and_caps() {
        for _ in 0..50 {
            let b0 = backoff_seconds(0);
            assert!((11..=19).contains(&b0), "{b0}");
            let b9 = backoff_seconds(9);
            assert!((225..=375).contains(&b9), "{b9}");
        }
    }
}
