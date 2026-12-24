use uuid::Uuid;

use super::person_roles_repo::{Grant, Revoke, get_by_id, insert, list, revoke};
use super::roles_repo::{ADMIN_ROLE_ID, OWNER_ROLE_ID, has_active_role};
use super::test_fixture::{FIXTURE_REASON, Fixture, fixture_or_skip};
use crate::domain::built_in_role::Refusal;

type TestResult = anyhow::Result<()>;

async fn admin(f: &Fixture, email: &str) -> anyhow::Result<Uuid> {
    let person = f.person(email).await?;
    f.make_admin(person).await?;
    assignment(f, person, ADMIN_ROLE_ID).await
}

async fn assignment(f: &Fixture, person: Uuid, role_id: Uuid) -> anyhow::Result<Uuid> {
    list(
        &f.db,
        &f.service_ctx()?,
        Some(person),
        Some(role_id),
        true,
        1,
    )
    .await?
    .first()
    .map(|row| row.person_role_id)
    .ok_or_else(|| anyhow::anyhow!("{person} does not hold {role_id}"))
}

#[tokio::test]
async fn revoking_an_admin_who_is_not_the_last_records_the_reason_given() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    admin(&f, "stays@person-roles.test").await?;
    let leaving = admin(&f, "leaves@person-roles.test").await?;

    let revoked = revoke(
        &f.db,
        &f.service_ctx()?,
        leaving,
        Uuid::now_v7(),
        Some("rotated off"),
    )
    .await?;

    assert_eq!(revoked, Revoke::Revoked);
    let row = get_by_id(&f.db, &f.service_ctx()?, leaving)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the revoked assignment vanished"))?;
    assert!(row.valid_to.is_some(), "the assignment must be closed");
    assert_eq!(row.reason.as_deref(), Some("rotated off"));
    Ok(())
}

#[tokio::test]
async fn the_last_admin_stays_even_when_the_revoke_names_a_reason() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let sole = admin(&f, "sole@person-roles.test").await?;

    let revoked = revoke(
        &f.db,
        &f.service_ctx()?,
        sole,
        Uuid::now_v7(),
        Some("one too many"),
    )
    .await?;

    assert_eq!(
        revoked,
        Revoke::Refused(Refusal::LastAdmin),
        "the tenant must keep its last admin"
    );
    let row = get_by_id(&f.db, &f.service_ctx()?, sole)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the assignment vanished"))?;
    assert!(row.valid_to.is_none(), "the assignment must stay open");
    assert_eq!(row.reason.as_deref(), Some(FIXTURE_REASON));
    Ok(())
}

#[tokio::test]
async fn a_grant_of_owner_and_a_revoke_of_admin_at_once_leave_no_owner_without_admin() -> TestResult
{
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let ctx = f.service_ctx()?;
    let owner = f.person("owner@person-roles.test").await?;
    f.make_owner(owner).await?;
    let other_connection = super::connect(f.url()).await?;

    for round in 0..20 {
        let person = f
            .person(&format!("raced-{round}@person-roles.test"))
            .await?;
        f.make_admin(person).await?;
        let admin_assignment = assignment(&f, person, ADMIN_ROLE_ID).await?;

        let (granted, revoked) = tokio::join!(
            insert(
                &f.db,
                Uuid::now_v7(),
                &ctx,
                person,
                OWNER_ROLE_ID,
                None,
                owner,
                None,
            ),
            revoke(&other_connection, &ctx, admin_assignment, owner, None),
        );

        let outcome = (granted?, revoked?);
        assert!(
            matches!(
                outcome,
                (Grant::Granted, Revoke::Refused(Refusal::OwnerKeepsAdmin))
                    | (Grant::Refused(Refusal::OwnerNeedsAdmin), Revoke::Revoked)
            ),
            "round {round}: exactly one of the two must succeed: {outcome:?}"
        );
        assert_eq!(
            has_active_role(&f.db, &ctx, person, OWNER_ROLE_ID).await?,
            has_active_role(&f.db, &ctx, person, ADMIN_ROLE_ID).await?,
            "round {round}: an owner must stay an admin"
        );
    }
    Ok(())
}
