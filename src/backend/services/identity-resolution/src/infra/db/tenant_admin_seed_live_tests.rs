use sea_orm::{ConnectionTrait, DbBackend, Statement};
use uuid::Uuid;

use crate::domain::built_in_role::BuiltInRole;
use crate::domain::resolution::EXCLUDED_PERSON;
use crate::domain::seed::Author;
use crate::domain::tenant_admin_seed::TenantAdmin;

use super::person_roles_repo::soft_delete;
use super::persons_repo::resolve_login_person_id;
use super::roles_repo::active_roles_of_person;
use super::tenant_admin_seed_repo::{SeedError, Seeded, SeededRole, seed_admin};
use super::test_fixture::{FIXTURE_REASON, Fixture, SOURCE_TYPE, fixture_or_skip};

type TestResult = anyhow::Result<()>;

fn admin_of(f: &Fixture, external_id: &str) -> TenantAdmin {
    TenantAdmin {
        tenant: f.tenant,
        source_type: SOURCE_TYPE.to_owned(),
        external_id: external_id.to_owned(),
        owner: false,
    }
}

fn now() -> sea_orm::prelude::DateTime {
    chrono::Utc::now().naive_utc()
}

async fn seed(f: &Fixture, admin: &TenantAdmin) -> Result<Seeded, SeedError> {
    seed_admin(&f.db, &f.service_ctx()?, admin, now()).await
}

async fn login(f: &Fixture, external_id: &str) -> anyhow::Result<Option<Uuid>> {
    resolve_login_person_id(&f.db, &f.service_ctx()?, SOURCE_TYPE, external_id).await
}

async fn roles(f: &Fixture, person: Uuid) -> anyhow::Result<Vec<String>> {
    Ok(active_roles_of_person(&f.db, &f.service_ctx()?, person)
        .await?
        .into_iter()
        .map(|role| role.name)
        .collect())
}

async fn revoke(f: &Fixture, person: Uuid, role: BuiltInRole) -> TestResult {
    let row =
        f.db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            "SELECT person_role_id FROM person_roles \
             WHERE insight_tenant_id = ? AND person_id = ? AND role_id = ? AND valid_to IS NULL",
            [
                f.tenant.as_bytes().to_vec().into(),
                person.as_bytes().to_vec().into(),
                role.id().as_bytes().to_vec().into(),
            ],
        ))
        .await?
        .ok_or_else(|| anyhow::anyhow!("the person has no active role"))?;
    let person_role_id = Uuid::from_slice(&row.try_get_by_index::<Vec<u8>>(0)?)?;

    soft_delete(
        &f.db,
        &f.service_ctx()?,
        person_role_id,
        Some("revoked in a test"),
    )
    .await?;
    Ok(())
}

async fn rows_of_tenant(f: &Fixture) -> anyhow::Result<(i64, i64)> {
    let mut counts = Vec::new();
    for table in ["persons", "person_roles"] {
        let row =
            f.db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::MySql,
                format!("SELECT COUNT(*) FROM {table} WHERE insight_tenant_id = ?"),
                [f.tenant.as_bytes().to_vec().into()],
            ))
            .await?
            .ok_or_else(|| anyhow::anyhow!("count query returned no row"))?;
        counts.push(row.try_get_by_index::<i64>(0)?);
    }
    Ok((counts[0], counts[1]))
}

#[tokio::test]
async fn a_seeded_admin_signs_in_as_admin_of_its_own_tenant_only() -> TestResult {
    let Some(a) = fixture_or_skip().await? else {
        return Ok(());
    };
    let b = a.in_another_tenant();
    let admin = admin_of(&a, "admin-a");

    let seeded = seed(&a, &admin).await?;

    assert_eq!(login(&a, "admin-a").await?, Some(seeded.person_id));
    assert_eq!(seeded.person_id, admin.binding(now()).person_id);
    assert_eq!(roles(&a, seeded.person_id).await?, vec!["admin"]);
    assert_eq!(
        login(&b, "admin-a").await?,
        None,
        "tenant B must not see it"
    );
    assert!(
        roles(&b, seeded.person_id).await?.is_empty(),
        "the role must not reach tenant B"
    );
    Ok(())
}

#[tokio::test]
async fn one_external_id_seeded_in_two_tenants_resolves_to_two_people() -> TestResult {
    let Some(a) = fixture_or_skip().await? else {
        return Ok(());
    };
    let b = a.in_another_tenant();

    let in_a = seed(&a, &admin_of(&a, "shared-admin")).await?;
    let in_b = seed(&b, &admin_of(&b, "shared-admin")).await?;

    assert_ne!(in_a.person_id, in_b.person_id);
    assert_eq!(login(&b, "shared-admin").await?, Some(in_b.person_id));
    assert!(
        roles(&b, in_a.person_id).await?.is_empty(),
        "the person of tenant A must have no role in tenant B"
    );
    Ok(())
}

#[tokio::test]
async fn a_rerun_writes_nothing() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let admin = admin_of(&f, "rerun-admin");
    let first = seed(&f, &admin).await?;
    let written = rows_of_tenant(&f).await?;

    let again = seed(&f, &admin).await?;

    assert!(first.binding_written);
    assert_eq!(first.admin, SeededRole::Granted);
    assert_eq!(
        again,
        Seeded {
            person_id: first.person_id,
            bound_by: Author::System,
            binding_written: false,
            admin: SeededRole::AlreadyActive,
            owner: None,
        }
    );
    assert_eq!(rows_of_tenant(&f).await?, written);
    Ok(())
}

#[tokio::test]
async fn an_account_already_bound_makes_its_person_the_admin() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let holder = f.person("holder@tenant-admin-seed.test").await?;
    f.bound_at("bound-admin", holder, FIXTURE_REASON, 60)
        .await?;

    let seeded = seed(&f, &admin_of(&f, "bound-admin")).await?;

    assert_eq!(seeded.person_id, holder);
    assert!(!seeded.binding_written, "the existing binding must stay");
    assert_eq!(roles(&f, holder).await?, vec!["admin"]);
    Ok(())
}

#[tokio::test]
async fn an_account_decided_as_not_a_person_gets_no_role() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    f.bound_at("excluded-admin", EXCLUDED_PERSON, FIXTURE_REASON, 60)
        .await?;
    let before = rows_of_tenant(&f).await?;

    let refused = seed(&f, &admin_of(&f, "excluded-admin")).await;

    assert!(matches!(refused, Err(SeedError::DecidedNotAPerson)));
    assert_eq!(rows_of_tenant(&f).await?, before);
    Ok(())
}

#[tokio::test]
async fn a_revoked_admin_stays_revoked_after_a_rerun() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let admin = admin_of(&f, "revoked-admin");
    let first = seed(&f, &admin).await?;
    revoke(&f, first.person_id, BuiltInRole::Admin).await?;

    let again = seed(&f, &admin).await?;

    assert_eq!(
        again.admin,
        SeededRole::Revoked,
        "the rerun must not grant the role again"
    );
    assert!(roles(&f, first.person_id).await?.is_empty());
    Ok(())
}

fn owner_of(f: &Fixture, external_id: &str) -> TenantAdmin {
    TenantAdmin {
        owner: true,
        ..admin_of(f, external_id)
    }
}

#[tokio::test]
async fn a_seeded_owner_is_also_an_admin_and_a_rerun_writes_nothing() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let owner = owner_of(&f, "owner");

    let first = seed(&f, &owner).await?;
    let written = rows_of_tenant(&f).await?;
    let again = seed(&f, &owner).await?;

    assert_eq!(first.owner, Some(SeededRole::Granted));
    assert_eq!(again.owner, Some(SeededRole::AlreadyActive));
    assert_eq!(roles(&f, first.person_id).await?, vec!["admin", "owner"]);
    assert_eq!(rows_of_tenant(&f).await?, written);
    Ok(())
}

#[tokio::test]
async fn an_admin_named_as_owner_later_becomes_an_owner() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let before = seed(&f, &admin_of(&f, "promoted")).await?;

    let after = seed(&f, &owner_of(&f, "promoted")).await?;

    assert_eq!(before.owner, None);
    assert_eq!(after.admin, SeededRole::AlreadyActive);
    assert_eq!(after.owner, Some(SeededRole::Granted));
    Ok(())
}

#[tokio::test]
async fn the_seed_names_who_bound_the_account_of_an_owner() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let holder = f.person("holder@tenant-admin-seed.test").await?;
    let author = Uuid::from_u128(0xAD);
    f.bound_at("system-bound", holder, FIXTURE_REASON, 60)
        .await?;
    f.bound_by_operator_at("operator-bound", holder, author, 60)
        .await?;

    let by_system = seed(&f, &owner_of(&f, "system-bound")).await?;
    let by_operator = seed(&f, &owner_of(&f, "operator-bound")).await?;

    assert_eq!(by_system.bound_by, Author::System);
    assert_eq!(by_operator.bound_by, Author::Operator(author));
    assert_eq!(by_operator.person_id, holder);
    Ok(())
}

#[tokio::test]
async fn an_owner_the_config_no_longer_names_keeps_the_role() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let owner = seed(&f, &owner_of(&f, "unnamed")).await?;

    seed(&f, &admin_of(&f, "unnamed")).await?;

    assert_eq!(roles(&f, owner.person_id).await?, vec!["admin", "owner"]);
    Ok(())
}

#[tokio::test]
async fn a_revoked_owner_stays_revoked_after_a_rerun() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let owner = owner_of(&f, "revoked-owner");
    let first = seed(&f, &owner).await?;
    revoke(&f, first.person_id, BuiltInRole::Owner).await?;

    let again = seed(&f, &owner).await?;

    assert_eq!(again.owner, Some(SeededRole::Revoked));
    assert_eq!(roles(&f, first.person_id).await?, vec!["admin"]);
    Ok(())
}

#[tokio::test]
async fn a_revoked_admin_does_not_become_an_owner() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let first = seed(&f, &admin_of(&f, "revoked-admin")).await?;
    revoke(&f, first.person_id, BuiltInRole::Admin).await?;

    let again = seed(&f, &owner_of(&f, "revoked-admin")).await?;

    assert_eq!(again.owner, Some(SeededRole::Revoked));
    assert!(roles(&f, first.person_id).await?.is_empty());
    Ok(())
}
