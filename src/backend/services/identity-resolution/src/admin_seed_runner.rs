use std::path::Path;

use anyhow::Context as _;
use sea_orm::DatabaseConnection;
use tracing::Instrument as _;

use crate::domain::job_context::job_ctx;
use crate::domain::tenant_admin_seed::{self, TenantAdmin};
use crate::infra::db::tenant_admin_seed_repo::{self, AdminRole, SeedError, Seeded};

pub async fn run(database_url: &str, file: &Path) -> anyhow::Result<()> {
    let json = std::fs::read_to_string(file)
        .with_context(|| format!("read the tenant admin file {}", file.display()))?;
    let admins = tenant_admin_seed::parse(&json)?;
    if admins.is_empty() {
        tracing::info!("The tenant admin file lists no admins. The seed writes nothing.");
        return Ok(());
    }

    let db = crate::infra::db::connect(database_url).await?;
    let failed = seed_each(&db, &admins).await;

    anyhow::ensure!(
        failed == 0,
        "the seed of {failed} of {} tenant admins failed",
        admins.len()
    );
    Ok(())
}

async fn seed_each(db: &DatabaseConnection, admins: &[TenantAdmin]) -> usize {
    let now = chrono::Utc::now().naive_utc();
    let mut failed = 0;

    for admin in admins {
        let ctx = match job_ctx(admin.tenant) {
            Ok(ctx) => ctx,
            Err(e) => {
                failed += 1;
                log_failed(admin, &e);
                continue;
            }
        };
        let seed = tenant_admin_seed_repo::seed_admin(db, &ctx, admin, now)
            .instrument(insight_log_context::tenant_span(admin.tenant));
        match seed.await {
            Ok(seeded) => log_seeded(admin, seeded),
            Err(SeedError::DecidedNotAPerson) => log_skipped_not_a_person(admin),
            Err(SeedError::Db(e)) => {
                failed += 1;
                log_failed(admin, &e);
            }
        }
    }
    failed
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
    match seeded.role {
        AdminRole::Granted | AdminRole::AlreadyActive => log_admin_seeded(admin, seeded),
        AdminRole::Revoked => log_revoked_admin_kept(admin, seeded),
    }
}

fn log_admin_seeded(admin: &TenantAdmin, seeded: Seeded) {
    tracing::info!(
        target: "audit",
        event = "tenant_admin_seeded",
        tenant_id = %admin.tenant,
        source_type = %admin.source_type,
        external_id = %admin.external_id,
        person_id = %seeded.person_id,
        binding_written = seeded.binding_written,
        role_granted = seeded.role == AdminRole::Granted,
        "Tenant admin seed completed."
    );
}

fn log_revoked_admin_kept(admin: &TenantAdmin, seeded: Seeded) {
    tracing::warn!(
        target: "audit",
        event = "tenant_admin_seed_revoked_kept",
        tenant_id = %admin.tenant,
        source_type = %admin.source_type,
        external_id = %admin.external_id,
        person_id = %seeded.person_id,
        "Tenant admin seed did not grant admin. The admin role of the person was revoked. Grant the role in the UI, or remove the account from tenants[].admins."
    );
}

#[cfg(test)]
mod tests {
    use crate::domain::resolution::EXCLUDED_PERSON;
    use crate::domain::tenant_admin_seed::TenantAdmin;
    use crate::infra::db::test_fixture::{FIXTURE_REASON, SOURCE_TYPE, fixture_or_skip};

    use super::seed_each;

    #[tokio::test]
    async fn an_excluded_admin_does_not_fail_the_run() -> anyhow::Result<()> {
        let Some(f) = fixture_or_skip().await? else {
            return Ok(());
        };
        f.bound_at("runner-excluded", EXCLUDED_PERSON, FIXTURE_REASON, 60)
            .await?;
        let admins = ["runner-excluded", "runner-admin"].map(|external_id| TenantAdmin {
            tenant: f.tenant,
            source_type: SOURCE_TYPE.to_owned(),
            external_id: external_id.to_owned(),
        });

        assert_eq!(seed_each(&f.db, &admins).await, 0);
        Ok(())
    }
}
