use super::persons_repo;
use super::test_fixture::{SOURCE_TYPE, fixture_or_skip};

type TestResult = anyhow::Result<()>;

#[tokio::test]
async fn a_login_id_two_tenants_hold_resolves_each_tenants_own_person() -> TestResult {
    let Some(ours) = fixture_or_skip().await? else {
        return Ok(());
    };
    let theirs = ours.in_another_tenant();
    let login = format!("login-{}", ours.tenant.simple());
    let our_person = ours
        .person(&format!("ours.{}@login.test", ours.tenant.simple()))
        .await?;
    let their_person = theirs
        .person(&format!("theirs.{}@login.test", theirs.tenant.simple()))
        .await?;
    ours.observed(our_person, "id", &login).await?;
    theirs.observed(their_person, "id", &login).await?;

    assert_eq!(
        persons_repo::resolve_login_person_id(&ours.db, &ours.service_ctx()?, SOURCE_TYPE, &login)
            .await?,
        Some(our_person),
        "a login must resolve the person of the token's tenant"
    );
    assert_eq!(
        persons_repo::resolve_login_person_id(
            &theirs.db,
            &theirs.service_ctx()?,
            SOURCE_TYPE,
            &login
        )
        .await?,
        Some(their_person),
        "the other tenant must still resolve its own person"
    );
    Ok(())
}

#[tokio::test]
async fn a_login_id_only_another_tenant_holds_resolves_nobody_here() -> TestResult {
    let Some(ours) = fixture_or_skip().await? else {
        return Ok(());
    };
    let theirs = ours.in_another_tenant();
    let login = format!("login-elsewhere-{}", ours.tenant.simple());
    let their_person = theirs
        .person(&format!("theirs.{}@login.test", theirs.tenant.simple()))
        .await?;
    theirs.observed(their_person, "id", &login).await?;

    assert_eq!(
        persons_repo::resolve_login_person_id(&ours.db, &ours.service_ctx()?, SOURCE_TYPE, &login)
            .await?,
        None,
        "a login another tenant holds must not sign in here"
    );
    Ok(())
}

#[tokio::test]
async fn a_view_as_address_two_tenants_hold_resolves_each_tenants_own_person() -> TestResult {
    let Some(ours) = fixture_or_skip().await? else {
        return Ok(());
    };
    let theirs = ours.in_another_tenant();
    let shared = format!("shared.{}@login.test", ours.tenant.simple());
    let our_person = ours.person(&shared).await?;
    let their_person = theirs.person(&shared).await?;

    assert_eq!(
        persons_repo::resolve_override_person_id_by_email(&ours.db, &ours.service_ctx()?, &shared)
            .await?,
        Some(our_person),
        "view-as must select the person of the caller's tenant"
    );
    assert_eq!(
        persons_repo::resolve_override_person_id_by_email(
            &theirs.db,
            &theirs.service_ctx()?,
            &shared
        )
        .await?,
        Some(their_person),
    );
    Ok(())
}

#[tokio::test]
async fn a_view_as_address_only_another_tenant_holds_resolves_nobody_here() -> TestResult {
    let Some(ours) = fixture_or_skip().await? else {
        return Ok(());
    };
    let theirs = ours.in_another_tenant();
    let address = format!("elsewhere.{}@login.test", theirs.tenant.simple());
    theirs.person(&address).await?;

    assert_eq!(
        persons_repo::resolve_override_person_id_by_email(&ours.db, &ours.service_ctx()?, &address)
            .await?,
        None,
        "view-as must not select a person of another tenant"
    );
    Ok(())
}
