use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use sea_orm::DatabaseConnection;
use tracing::Instrument as _;

use crate::domain::built_in_role::BuiltInRole;
use crate::domain::job_context::job_ctx;
use crate::domain::seed::Author;
use crate::domain::tenant_admin_seed::{self, TenantAdmin};
use crate::infra::db::SeedLockGuard;
use crate::infra::db::tenant_admin_seed_repo::{self, SeedError, Seeded, SeededRole};

const LOCK_WAIT: LockWait = LockWait {
    per_tenant_secs: 60,
    run_budget_secs: 90,
};

// INVARIANT: keep `run_budget_secs` well under `activeDeadlineSeconds` of the seed-admins hook Job, so the first run reaches every tenant.
#[derive(Debug, Clone, Copy)]
struct LockWait {
    per_tenant_secs: u32,
    run_budget_secs: u32,
}

impl LockWait {
    fn next_secs(self, waited: Duration) -> u32 {
        let waited_secs = u32::try_from(waited.as_secs()).unwrap_or(u32::MAX);
        self.run_budget_secs
            .saturating_sub(waited_secs)
            .min(self.per_tenant_secs)
    }
}

pub async fn run(database_url: &str, file: &Path) -> anyhow::Result<()> {
    let json = std::fs::read_to_string(file)
        .with_context(|| format!("read the tenant admin file {}", file.display()))?;
    let admins = tenant_admin_seed::parse(&json)?;
    if admins.is_empty() {
        tracing::info!("The tenant admin file lists no admins. The seed writes nothing.");
        return Ok(());
    }

    let db = crate::infra::db::connect(database_url).await?;
    let failed = seed_each(database_url, &db, &admins, LOCK_WAIT).await;

    anyhow::ensure!(
        failed == 0,
        "the seed of {failed} of {} tenant admins failed",
        admins.len()
    );
    Ok(())
}

async fn seed_each(
    database_url: &str,
    db: &DatabaseConnection,
    admins: &[TenantAdmin],
    lock_wait: LockWait,
) -> usize {
    let now = chrono::Utc::now().naive_utc();
    let started = Instant::now();
    let mut failed = 0;

    for tenant_admins in admins.chunk_by(|a, b| a.tenant == b.tenant) {
        let wait_secs = lock_wait.next_secs(started.elapsed());
        failed += seed_tenant(database_url, db, tenant_admins, wait_secs, now).await;
    }
    failed
}

async fn seed_tenant(
    database_url: &str,
    db: &DatabaseConnection,
    admins: &[TenantAdmin],
    lock_wait_secs: u32,
    now: sea_orm::prelude::DateTime,
) -> usize {
    let Some(tenant) = admins.first().map(|admin| admin.tenant) else {
        return 0;
    };
    let ctx = match job_ctx(tenant) {
        Ok(ctx) => ctx,
        Err(e) => {
            return fail_all(admins, |admin| log_failed(admin, &e));
        }
    };
    let lock = match SeedLockGuard::acquire(database_url, &ctx, lock_wait_secs).await {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            return fail_all(admins, |admin| log_lock_busy(admin, lock_wait_secs));
        }
        Err(e) => {
            return fail_all(admins, |admin| log_failed(admin, &e));
        }
    };

    let mut failed = 0;
    for admin in admins {
        let seed = tenant_admin_seed_repo::seed_admin(db, &ctx, admin, now)
            .instrument(insight_log_context::tenant_span(tenant))
            .await;
        match seed {
            Ok(seeded) => log_seeded(admin, seeded),
            Err(SeedError::DecidedNotAPerson) => log_skipped_not_a_person(admin),
            Err(SeedError::Db(e)) => {
                failed += 1;
                log_failed(admin, &e);
            }
        }
    }
    lock.release().await;
    failed
}

fn fail_all(admins: &[TenantAdmin], log: impl Fn(&TenantAdmin)) -> usize {
    for admin in admins {
        log(admin);
    }
    admins.len()
}

fn log_failed(admin: &TenantAdmin, e: &anyhow::Error) {
    tracing::error!(
        tenant_id = %admin.tenant,
        source_type = %admin.source_type,
        external_id = %admin.external_id,
        error = %format!("{e:#}"),
        "Tenant admin seed failed. The admin cannot sign in as admin."
    );
}

fn log_lock_busy(admin: &TenantAdmin, waited_secs: u32) {
    tracing::error!(
        tenant_id = %admin.tenant,
        source_type = %admin.source_type,
        external_id = %admin.external_id,
        waited_secs,
        "Tenant admin seed failed. A persons seed of the tenant holds the seed lock. The Job retries the seed."
    );
}

// INVARIANT: not-a-person never fails the Job. A failed post-upgrade hook blocks every later upgrade.
fn log_skipped_not_a_person(admin: &TenantAdmin) {
    tracing::error!(
        tenant_id = %admin.tenant,
        source_type = %admin.source_type,
        external_id = %admin.external_id,
        "Tenant admin seed skipped the account. The account is decided as not-a-person in the tenant. Remove it from tenants[].admins or undo the exclusion."
    );
}

fn log_seeded(admin: &TenantAdmin, seeded: Seeded) {
    let owner = seeded.owner.map(|owner| (BuiltInRole::Owner, owner));
    for (role, outcome) in [(BuiltInRole::Admin, seeded.admin)]
        .into_iter()
        .chain(owner)
    {
        match (role, outcome, seeded.bound_by) {
            (BuiltInRole::Owner, SeededRole::Granted, Author::Operator(author)) => {
                log_owner_of_operator_binding(admin, seeded, author);
            }
            (_, SeededRole::Granted | SeededRole::AlreadyActive, _) => {
                log_role_seeded(admin, seeded, role, outcome);
            }
            (_, SeededRole::Revoked, _) => log_revoked_role_kept(admin, seeded, role),
        }
    }
}

fn log_role_seeded(admin: &TenantAdmin, seeded: Seeded, role: BuiltInRole, outcome: SeededRole) {
    tracing::info!(
        target: "audit",
        event = "tenant_admin_seeded",
        tenant_id = %admin.tenant,
        source_type = %admin.source_type,
        external_id = %admin.external_id,
        person_id = %seeded.person_id,
        binding_written = seeded.binding_written,
        role = ?role,
        role_granted = outcome == SeededRole::Granted,
        "Tenant admin seed completed."
    );
}

fn log_owner_of_operator_binding(admin: &TenantAdmin, seeded: Seeded, author: uuid::Uuid) {
    tracing::warn!(
        target: "audit",
        event = "tenant_owner_seeded_on_operator_binding",
        tenant_id = %admin.tenant,
        source_type = %admin.source_type,
        external_id = %admin.external_id,
        person_id = %seeded.person_id,
        binding_author_person_id = %author,
        "Tenant admin seed granted the owner role. An admin bound the account to this person. Check that the person is the owner that tenants[].admins names."
    );
}

fn log_revoked_role_kept(admin: &TenantAdmin, seeded: Seeded, role: BuiltInRole) {
    tracing::warn!(
        target: "audit",
        event = "tenant_admin_seed_revoked_kept",
        tenant_id = %admin.tenant,
        source_type = %admin.source_type,
        external_id = %admin.external_id,
        person_id = %seeded.person_id,
        role = ?role,
        "Tenant admin seed did not grant the role. A revoke ended the role, or ended the admin role that an owner needs. Grant the role again, or change tenants[].admins."
    );
}

#[cfg(test)]
mod tests {
    use insight_log_context::test_support::capture_output;
    use uuid::Uuid;

    use crate::domain::resolution::EXCLUDED_PERSON;
    use crate::domain::seed::Author;
    use crate::domain::tenant_admin_seed::TenantAdmin;
    use crate::infra::db::persons_repo::resolve_login_person_id;
    use crate::infra::db::test_fixture::{FIXTURE_REASON, Fixture, SOURCE_TYPE, fixture_or_skip};

    use super::{LockWait, Seeded, SeededRole, log_seeded, seed_each};

    const SHORT_WAIT: LockWait = LockWait {
        per_tenant_secs: 1,
        run_budget_secs: 1,
    };

    fn admin_of(f: &Fixture, external_id: &str) -> TenantAdmin {
        TenantAdmin {
            tenant: f.tenant,
            source_type: SOURCE_TYPE.to_owned(),
            external_id: external_id.to_owned(),
            owner: false,
        }
    }

    async fn login(f: &Fixture, external_id: &str) -> anyhow::Result<Option<Uuid>> {
        resolve_login_person_id(&f.db, &f.service_ctx()?, SOURCE_TYPE, external_id).await
    }

    #[tokio::test]
    async fn an_excluded_admin_does_not_fail_the_run() -> anyhow::Result<()> {
        let Some(f) = fixture_or_skip().await? else {
            return Ok(());
        };
        f.bound_at("runner-excluded", EXCLUDED_PERSON, FIXTURE_REASON, 60)
            .await?;
        let admins =
            ["runner-excluded", "runner-admin"].map(|external_id| admin_of(&f, external_id));

        assert_eq!(seed_each(f.url(), &f.db, &admins, SHORT_WAIT).await, 0);
        Ok(())
    }

    #[tokio::test]
    async fn the_seed_waits_for_a_persons_seed_of_the_tenant() -> anyhow::Result<()> {
        let Some(f) = fixture_or_skip().await? else {
            return Ok(());
        };
        let admins = [admin_of(&f, "runner-locked")];
        let persons_seed = f.seed_lock().await?;

        let failed = seed_each(f.url(), &f.db, &admins, SHORT_WAIT).await;
        let while_locked = login(&f, "runner-locked").await?;
        persons_seed.release().await;

        assert_eq!(failed, 1, "a busy seed lock must fail the admin");
        assert_eq!(
            while_locked, None,
            "the seed must write nothing while the lock is busy"
        );
        assert_eq!(seed_each(f.url(), &f.db, &admins, SHORT_WAIT).await, 0);
        assert!(login(&f, "runner-locked").await?.is_some());
        Ok(())
    }

    #[tokio::test]
    async fn a_persons_seed_of_another_tenant_does_not_block_the_seed() -> anyhow::Result<()> {
        let Some(a) = fixture_or_skip().await? else {
            return Ok(());
        };
        let b = a.in_another_tenant();
        let persons_seed_of_b = b.seed_lock().await?;

        let failed = seed_each(a.url(), &a.db, &[admin_of(&a, "runner-other")], SHORT_WAIT).await;
        persons_seed_of_b.release().await;

        assert_eq!(failed, 0);
        assert!(login(&a, "runner-other").await?.is_some());
        assert_eq!(login(&b, "runner-other").await?, None);
        Ok(())
    }

    #[tokio::test]
    async fn a_busy_tenant_costs_one_wait_for_all_its_admins() -> anyhow::Result<()> {
        let Some(f) = fixture_or_skip().await? else {
            return Ok(());
        };
        let admins =
            ["runner-1", "runner-2", "runner-3"].map(|external_id| admin_of(&f, external_id));
        let wait = LockWait {
            per_tenant_secs: 2,
            run_budget_secs: 60,
        };
        let persons_seed = f.seed_lock().await?;

        let started = std::time::Instant::now();
        let failed = seed_each(f.url(), &f.db, &admins, wait).await;
        let waited = started.elapsed();
        persons_seed.release().await;

        assert_eq!(failed, 3);
        assert!(
            waited < std::time::Duration::from_secs(4),
            "the tenant must wait once, not once per admin: {waited:?}"
        );
        Ok(())
    }

    #[test]
    fn an_owner_grant_on_the_binding_of_an_admin_is_a_warning() {
        let admin = TenantAdmin {
            tenant: Uuid::from_u128(1),
            source_type: SOURCE_TYPE.to_owned(),
            external_id: "runner-owner".to_owned(),
            owner: true,
        };
        let author = Uuid::from_u128(0xAD);

        for (case, bound_by, owner, warns) in [
            ("system", Author::System, SeededRole::Granted, false),
            ("admin", Author::Operator(author), SeededRole::Granted, true),
            (
                "admin, a second run",
                Author::Operator(author),
                SeededRole::AlreadyActive,
                false,
            ),
        ] {
            let output = capture_output(|| {
                log_seeded(
                    &admin,
                    Seeded {
                        person_id: Uuid::from_u128(2),
                        bound_by,
                        binding_written: false,
                        admin: SeededRole::AlreadyActive,
                        owner: Some(owner),
                    },
                );
            });

            assert_eq!(output.contains("WARN"), warns, "{case}: {output}");
            assert_eq!(
                output.contains(&author.to_string()),
                warns,
                "{case}: {output}"
            );
            assert_eq!(output.lines().count(), 2, "{case}: {output}");
        }
    }

    #[test]
    fn the_wait_for_a_lock_stays_in_the_budget_of_the_run() {
        let wait = LockWait {
            per_tenant_secs: 60,
            run_budget_secs: 90,
        };
        for (waited_secs, expected) in [(0, 60), (60, 30), (90, 0), (300, 0)] {
            assert_eq!(
                wait.next_secs(std::time::Duration::from_secs(waited_secs)),
                expected,
                "after {waited_secs} s"
            );
        }
    }
}
