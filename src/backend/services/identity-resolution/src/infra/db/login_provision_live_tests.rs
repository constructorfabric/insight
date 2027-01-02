use toolkit_security::SecurityContext;
use uuid::Uuid;

use crate::domain::login_bootstrap::{Refusal, decide, parse_principal, provisioning_tenant};
use crate::infra::identity_evidence::ObservedAccount;

use super::persons_repo::resolve_login_person_id;
use super::resolution_repo::append_binding_if_unbound;
use super::test_fixture::{Fixture, SOURCE_TYPE, fixture_or_skip};

type TestResult = anyhow::Result<()>;

#[derive(Debug)]
enum Outcome {
    Provisioned(Uuid),
    Refused(Refusal),
}

fn token_of(tenant: Uuid) -> anyhow::Result<SecurityContext> {
    SecurityContext::builder()
        .subject_id(Uuid::now_v7())
        .subject_type("service")
        .subject_tenant_id(tenant)
        .build()
        .map_err(|e| anyhow::anyhow!("build security context: {e:?}"))
}

fn observed(f: &Fixture) -> ObservedAccount {
    ObservedAccount {
        source_id: f.source_id,
        is_closed: false,
        email: None,
    }
}

async fn sign_in(
    f: &Fixture,
    ctx: &SecurityContext,
    asserted: Uuid,
    external_id: &str,
) -> anyhow::Result<Outcome> {
    let principal = match parse_principal(SOURCE_TYPE, external_id, asserted) {
        Ok(principal) => principal,
        Err(refusal) => return Ok(Outcome::Refused(refusal)),
    };
    let tenant = match provisioning_tenant(principal.asserted_tenant, ctx) {
        Ok(tenant) => tenant,
        Err(refusal) => return Ok(Outcome::Refused(refusal)),
    };

    let now = chrono::Utc::now().naive_utc();
    let row = decide(principal, &observed(f), tenant, now)
        .map_err(|r| anyhow::anyhow!("decide refused: {r:?}"))?;
    append_binding_if_unbound(&f.db, ctx, &row).await?;

    let person = resolve_login_person_id(&f.db, ctx, SOURCE_TYPE, external_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the provisioned account resolves to no person"))?;
    Ok(Outcome::Provisioned(person))
}

fn external_id(name: &str) -> String {
    format!("{name}-{}", Uuid::now_v7().simple())
}

async fn login(f: &Fixture, external_id: &str) -> anyhow::Result<Option<Uuid>> {
    resolve_login_person_id(&f.db, &f.service_ctx()?, SOURCE_TYPE, external_id).await
}

#[tokio::test]
async fn a_sign_in_provisions_the_person_in_the_tenant_of_the_token() -> TestResult {
    let Some(a) = fixture_or_skip().await? else {
        return Ok(());
    };
    let b = a.in_another_tenant();

    let user = external_id("user-b");

    let outcome = sign_in(&b, &b.service_ctx()?, b.tenant, &user).await?;

    let Outcome::Provisioned(person) = outcome else {
        anyhow::bail!("a sign-in of tenant B must provision, got {outcome:?}");
    };
    assert_eq!(login(&b, &user).await?, Some(person));
    assert_eq!(
        login(&a, &user).await?,
        None,
        "a token of tenant A must not find the person of tenant B"
    );
    Ok(())
}

#[tokio::test]
async fn a_token_of_one_tenant_never_provisions_in_another() -> TestResult {
    let Some(a) = fixture_or_skip().await? else {
        return Ok(());
    };
    let b = a.in_another_tenant();

    let user = external_id("user-ab");

    let outcome = sign_in(&b, &a.service_ctx()?, b.tenant, &user).await?;

    assert!(
        matches!(outcome, Outcome::Refused(Refusal::TenantMismatch)),
        "a token of tenant A asserting tenant B must be refused, got {outcome:?}"
    );
    assert_eq!(login(&b, &user).await?, None, "nothing written in B");
    assert_eq!(login(&a, &user).await?, None, "nothing written in A");
    Ok(())
}

#[tokio::test]
async fn a_sign_in_without_a_tenant_is_refused() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let user = external_id("user-nil");

    for (case, token, asserted) in [
        ("the token has no tenant", Uuid::nil(), f.tenant),
        ("nothing names a tenant", Uuid::nil(), Uuid::nil()),
        ("the request names no tenant", f.tenant, Uuid::nil()),
    ] {
        let outcome = sign_in(&f, &token_of(token)?, asserted, &user).await?;
        assert!(
            matches!(outcome, Outcome::Refused(_)),
            "should refuse: {case}, got {outcome:?}"
        );
    }
    assert_eq!(login(&f, &user).await?, None, "nothing written");
    Ok(())
}

#[tokio::test]
async fn an_account_bound_in_one_tenant_does_not_block_its_sign_in_in_another() -> TestResult {
    let Some(a) = fixture_or_skip().await? else {
        return Ok(());
    };
    let b = a.in_another_tenant();
    let user = external_id("user-both");

    let in_a = sign_in(&a, &a.service_ctx()?, a.tenant, &user).await?;
    let in_b = sign_in(&b, &b.service_ctx()?, b.tenant, &user).await?;

    let (Outcome::Provisioned(in_a), Outcome::Provisioned(in_b)) = (in_a, in_b) else {
        anyhow::bail!("both tenants must provision their own person");
    };
    assert_ne!(in_a, in_b, "one person must not span two tenants");
    assert_eq!(login(&a, &user).await?, Some(in_a));
    assert_eq!(login(&b, &user).await?, Some(in_b));
    Ok(())
}
