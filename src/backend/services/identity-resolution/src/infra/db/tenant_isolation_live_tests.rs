use uuid::Uuid;

use super::ops_repo::{self, PERSONS_SEED_OP};
use super::persons_log_repo::MariaDbPersonsLogReader;
use super::roles_repo::{self, ADMIN_ROLE_ID};
use super::test_fixture::{FIXTURE_REASON, Fixture, fixture_or_skip};
use super::{person_roles_repo, persons_repo, resolution_repo, seed_repo, visibility_repo};
use crate::domain::seed::casefold_email;
use crate::domain::sync_service::PersonsLogReader;

type TestResult = anyhow::Result<()>;

const LIMIT: u64 = 100;

async fn two_tenants() -> anyhow::Result<Option<(Fixture, Fixture)>> {
    let Some(ours) = fixture_or_skip().await? else {
        return Ok(None);
    };
    let theirs = ours.in_another_tenant();
    Ok(Some((ours, theirs)))
}

fn email(f: &Fixture, name: &str) -> String {
    format!("{name}.{}@isolation.test", f.tenant.simple())
}

#[tokio::test]
async fn a_person_of_one_tenant_is_absent_in_another() -> TestResult {
    let Some((ours, theirs)) = two_tenants().await? else {
        return Ok(());
    };
    let person = ours.person(&email(&ours, "kim")).await?;
    let (ctx, other) = (ours.service_ctx()?, theirs.service_ctx()?);

    assert!(persons_repo::person_exists(&ours.db, &ctx, person).await?);
    assert!(!persons_repo::person_exists(&ours.db, &other, person).await?);
    assert!(!resolution_repo::person_exists(&ours.db, &other, person).await?);
    assert!(
        persons_repo::fetch_person_observations(&ours.db, &other, person)
            .await?
            .is_empty(),
        "another tenant must not read the observations"
    );
    assert!(
        persons_repo::person_cards(&ours.db, &other, &[person])
            .await?
            .is_empty()
    );
    assert!(
        resolution_repo::accounts_of_person(&ours.db, &other, person)
            .await?
            .is_empty(),
        "another tenant must not read the accounts"
    );
    Ok(())
}

#[tokio::test]
async fn the_seed_reads_only_the_tenant_of_its_context() -> TestResult {
    let Some((ours, theirs)) = two_tenants().await? else {
        return Ok(());
    };
    let address = email(&ours, "lee");
    ours.person(&address).await?;
    ours.account_holder(&email(&ours, "holder")).await?;

    let other = theirs.service_ctx()?;
    let emails = seed_repo::latest_email_to_person(&ours.db, &other).await?;
    let bindings = seed_repo::known_account_bindings(&ours.db, &other).await?;

    assert!(
        !emails.contains_key(&casefold_email(&address)),
        "another tenant must not see the address"
    );
    assert!(
        bindings.keys().all(|key| key.source_id != ours.source_id),
        "another tenant must not see the accounts"
    );
    Ok(())
}

#[tokio::test]
async fn the_persons_log_of_one_tenant_holds_no_rows_of_another() -> TestResult {
    let Some((ours, theirs)) = two_tenants().await? else {
        return Ok(());
    };
    ours.person(&email(&ours, "ana")).await?;
    let reader = MariaDbPersonsLogReader::new(&ours.db);

    let rows = reader.read_tenant(&ours.service_ctx()?).await?;
    let foreign = reader.read_tenant(&theirs.service_ctx()?).await?;

    assert!(!rows.is_empty());
    assert!(rows.iter().all(|r| r.insight_tenant_id == ours.tenant));
    assert!(foreign.is_empty(), "a new tenant has no log rows");
    assert_eq!(reader.latest_id(&theirs.service_ctx()?).await?, None);
    Ok(())
}

#[tokio::test]
async fn a_role_grant_is_invisible_and_irrevocable_from_another_tenant() -> TestResult {
    let Some((ours, theirs)) = two_tenants().await? else {
        return Ok(());
    };
    let person = ours.person(&email(&ours, "ida")).await?;
    let (ctx, other) = (ours.service_ctx()?, theirs.service_ctx()?);
    let grant = Uuid::now_v7();
    person_roles_repo::insert(
        &ours.db,
        grant,
        &ctx,
        person,
        ADMIN_ROLE_ID,
        None,
        person,
        Some(FIXTURE_REASON),
    )
    .await?;
    ours.make_admin(ours.person(&email(&ours, "second")).await?)
        .await?;

    assert!(roles_repo::has_active_role(&ours.db, &ctx, person, ADMIN_ROLE_ID).await?);
    assert!(!roles_repo::has_active_role(&ours.db, &other, person, ADMIN_ROLE_ID).await?);
    assert!(
        roles_repo::active_roles_of_person(&ours.db, &other, person)
            .await?
            .is_empty()
    );
    assert!(
        person_roles_repo::get_by_id(&ours.db, &other, grant)
            .await?
            .is_none()
    );
    assert!(
        person_roles_repo::list(&ours.db, &other, Some(person), None, false, LIMIT)
            .await?
            .is_empty()
    );
    assert_eq!(
        person_roles_repo::soft_delete(&ours.db, &other, grant, None).await?,
        0
    );
    assert_eq!(
        person_roles_repo::try_soft_delete_protecting_last_admin(
            &ours.db,
            &other,
            grant,
            ADMIN_ROLE_ID,
            None
        )
        .await?,
        0,
        "another tenant must not revoke the grant"
    );
    assert!(roles_repo::has_active_role(&ours.db, &ctx, person, ADMIN_ROLE_ID).await?);
    Ok(())
}

#[tokio::test]
async fn a_visibility_grant_is_invisible_and_irrevocable_from_another_tenant() -> TestResult {
    let Some((ours, theirs)) = two_tenants().await? else {
        return Ok(());
    };
    let viewer = ours.person(&email(&ours, "vic")).await?;
    let (ctx, other) = (ours.service_ctx()?, theirs.service_ctx()?);
    let grant = Uuid::now_v7();
    visibility_repo::insert(
        &ours.db,
        grant,
        &ctx,
        viewer,
        None,
        None,
        viewer,
        Some(FIXTURE_REASON),
    )
    .await?;

    assert!(
        visibility_repo::get_by_id(&ours.db, &other, grant)
            .await?
            .is_none()
    );
    assert!(
        visibility_repo::list(&ours.db, &other, Some(viewer), None, false, LIMIT)
            .await?
            .is_empty()
    );
    assert_eq!(
        visibility_repo::soft_delete(&ours.db, &other, grant, None).await?,
        0
    );
    let kept = visibility_repo::get_by_id(&ours.db, &ctx, grant)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the grant vanished"))?;
    assert!(kept.valid_to.is_none(), "the grant must stay open");
    Ok(())
}

#[tokio::test]
async fn an_operation_of_one_tenant_is_absent_in_another() -> TestResult {
    let Some((ours, theirs)) = two_tenants().await? else {
        return Ok(());
    };
    let (ctx, other) = (ours.service_ctx()?, theirs.service_ctx()?);
    let operation = Uuid::now_v7();
    ops_repo::enqueue(
        &ours.db,
        operation,
        PERSONS_SEED_OP,
        &ctx,
        Uuid::nil(),
        None,
    )
    .await?;

    let found = ops_repo::get_by_id(&ours.db, &ctx, operation).await?;

    assert_eq!(
        found.map(|op| op.insight_tenant_id),
        Some(ours.tenant),
        "the operation is written in the tenant of its context"
    );
    assert!(
        ops_repo::get_by_id(&ours.db, &other, operation)
            .await?
            .is_none()
    );
    assert!(
        ops_repo::list(&ours.db, &other, Some(PERSONS_SEED_OP), None, LIMIT)
            .await?
            .is_empty()
    );
    Ok(())
}
