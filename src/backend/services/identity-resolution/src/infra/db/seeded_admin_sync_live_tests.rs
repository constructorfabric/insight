use uuid::Uuid;

use crate::domain::seed::IdentityInputRow;
use crate::domain::seed_service::{SeedSummary, seed_from_rows};
use crate::domain::tenant_admin_seed::TenantAdmin;

use super::persons_repo::resolve_login_person_id;
use super::roles_repo::active_roles_of_person;
use super::seed_repo::MariaDbSeedStore;
use super::tenant_admin_seed_repo::{SeededRole, seed_admin};
use super::test_fixture::{Fixture, SOURCE_TYPE, fixture_or_skip};

type TestResult = anyhow::Result<()>;

const OTHER_SOURCE_TYPE: &str = "github";

fn now() -> sea_orm::prelude::DateTime {
    chrono::Utc::now().naive_utc()
}

fn admin_of(f: &Fixture, external_id: &str) -> TenantAdmin {
    TenantAdmin {
        tenant: f.tenant,
        source_type: SOURCE_TYPE.to_owned(),
        external_id: external_id.to_owned(),
        owner: false,
    }
}

fn account_rows(
    f: &Fixture,
    source_type: &str,
    account_id: &str,
    email: &str,
    synced_at: sea_orm::prelude::DateTime,
) -> Vec<IdentityInputRow> {
    [("id", account_id), ("email", email)]
        .into_iter()
        .map(|(value_type, value)| IdentityInputRow {
            source_type: source_type.to_owned(),
            source_id: f.source_id,
            source_account_id: account_id.to_owned(),
            value_type: value_type.to_owned(),
            value: value.to_owned(),
            synced_at,
            is_delete: false,
        })
        .collect()
}

async fn persons_seed(f: &Fixture, rows: Vec<IdentityInputRow>) -> anyhow::Result<SeedSummary> {
    let lock = f.seed_lock().await?;
    let store = MariaDbSeedStore::new(&f.db, &lock);
    let summary = seed_from_rows(
        rows,
        &store,
        &f.service_ctx()?,
        Uuid::nil(),
        None,
        Uuid::now_v7,
    )
    .await;
    lock.release().await;
    summary
}

async fn login(f: &Fixture, source_type: &str, external_id: &str) -> anyhow::Result<Option<Uuid>> {
    resolve_login_person_id(&f.db, &f.service_ctx()?, source_type, external_id).await
}

async fn roles(f: &Fixture, person: Uuid) -> anyhow::Result<Vec<String>> {
    Ok(active_roles_of_person(&f.db, &f.service_ctx()?, person)
        .await?
        .into_iter()
        .map(|role| role.name)
        .collect())
}

#[tokio::test]
async fn a_directory_account_of_a_seeded_admin_joins_the_seeded_person() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let admin = admin_of(&f, "admin-oid");
    let seeded = seed_admin(&f.db, &f.service_ctx()?, &admin, now()).await?;
    let synced_at = now();
    let mut rows = account_rows(&f, SOURCE_TYPE, "admin-oid", "admin@example.com", synced_at);
    rows.extend(account_rows(
        &f,
        OTHER_SOURCE_TYPE,
        "admin-handle",
        "admin@example.com",
        synced_at,
    ));

    let summary = persons_seed(&f, rows).await?;

    assert_eq!(summary.minted, 0, "the seed must not mint a second person");
    assert_eq!(
        login(&f, SOURCE_TYPE, "admin-oid").await?,
        Some(seeded.person_id),
        "the sign-in must resolve to the seeded person"
    );
    assert_eq!(
        login(&f, OTHER_SOURCE_TYPE, "admin-handle").await?,
        Some(seeded.person_id),
        "an account with the same address must join the seeded person"
    );
    assert_eq!(roles(&f, seeded.person_id).await?, vec!["admin"]);

    let again = seed_admin(&f.db, &f.service_ctx()?, &admin, now()).await?;
    assert_eq!(again.person_id, seeded.person_id);
    assert_eq!(again.admin, SeededRole::AlreadyActive);
    Ok(())
}

#[tokio::test]
async fn a_seeded_admin_claims_no_account_of_another_tenant() -> TestResult {
    let Some(a) = fixture_or_skip().await? else {
        return Ok(());
    };
    let b = a.in_another_tenant();
    let seeded = seed_admin(&a.db, &a.service_ctx()?, &admin_of(&a, "shared-oid"), now()).await?;

    let summary = persons_seed(
        &b,
        account_rows(&b, SOURCE_TYPE, "shared-oid", "user@example.com", now()),
    )
    .await?;

    let in_b = login(&b, SOURCE_TYPE, "shared-oid").await?;
    assert_eq!(summary.minted, 1, "tenant B must get a person of its own");
    assert!(in_b.is_some());
    assert_ne!(
        in_b,
        Some(seeded.person_id),
        "tenant B must not get the admin of tenant A"
    );
    assert_eq!(
        login(&a, SOURCE_TYPE, "shared-oid").await?,
        Some(seeded.person_id),
        "the sync of tenant B must not move the admin of tenant A"
    );
    assert!(roles(&b, seeded.person_id).await?.is_empty());
    Ok(())
}
