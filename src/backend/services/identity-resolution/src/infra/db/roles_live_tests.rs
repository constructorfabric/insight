use uuid::Uuid;

use super::person_roles_repo::{self, Grant};
use super::roles_repo::{
    ADMIN_ROLE_ID, InsertRoleError, RoleScope, count_active_assignments, get_by_id, get_by_name,
    insert_role, list_visible, try_delete_if_unused,
};
use super::test_fixture::fixture_or_skip;

type TestResult = anyhow::Result<()>;

#[tokio::test]
async fn an_insert_that_loses_the_name_to_another_role_reports_the_name_taken() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let ctx = f.service_ctx()?;
    let name = format!("auditor-{}", Uuid::now_v7().simple());
    let first = Uuid::now_v7();
    insert_role(&f.db, &ctx, first, &name).await?;

    let second = insert_role(&f.db, &ctx, Uuid::now_v7(), &name).await;

    try_delete_if_unused(&f.db, &ctx, first).await?;
    assert!(
        matches!(second, Err(InsertRoleError::NameTaken)),
        "a second role of one name must report the name taken: {second:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_role_of_one_tenant_is_absent_in_another() -> TestResult {
    let Some(ours) = fixture_or_skip().await? else {
        return Ok(());
    };
    let theirs = ours.in_another_tenant();
    let (ctx, other) = (ours.service_ctx()?, theirs.service_ctx()?);
    let name = format!("auditor-{}", Uuid::now_v7().simple());
    let role = Uuid::now_v7();
    insert_role(&ours.db, &ctx, role, &name).await?;
    let holder = theirs.person("holder@roles-live.test").await?;

    assert!(get_by_id(&ours.db, &other, role).await?.is_none());
    assert!(get_by_name(&ours.db, &other, &name).await?.is_none());
    assert!(
        list_visible(&ours.db, &other)
            .await?
            .iter()
            .all(|r| r.role_id != role),
        "another tenant must not list the role"
    );
    let grant = person_roles_repo::insert(
        &ours.db,
        Uuid::now_v7(),
        &other,
        holder,
        role,
        None,
        holder,
        None,
    )
    .await?;
    assert_eq!(
        grant,
        Grant::UnknownRole,
        "another tenant must not grant the role"
    );
    assert_eq!(count_active_assignments(&ours.db, &ctx, role).await?, 0);
    assert_eq!(
        try_delete_if_unused(&ours.db, &other, role).await?,
        0,
        "another tenant must not delete the role"
    );

    let mirror = Uuid::now_v7();
    insert_role(&ours.db, &other, mirror, &name).await?;
    assert_eq!(
        get_by_name(&ours.db, &ctx, &name).await?.map(|r| r.role_id),
        Some(role),
        "each tenant must read its own role of a shared name"
    );

    assert_eq!(try_delete_if_unused(&ours.db, &other, mirror).await?, 1);
    assert_eq!(try_delete_if_unused(&ours.db, &ctx, role).await?, 1);
    Ok(())
}

#[tokio::test]
async fn every_tenant_reads_the_built_in_role_and_none_deletes_it() -> TestResult {
    let Some(ours) = fixture_or_skip().await? else {
        return Ok(());
    };
    let theirs = ours.in_another_tenant();

    for f in [&ours, &theirs] {
        let ctx = f.service_ctx()?;
        let admin = get_by_id(&f.db, &ctx, ADMIN_ROLE_ID).await?;
        assert_eq!(
            admin.map(|r| r.scope),
            Some(RoleScope::BuiltIn),
            "tenant {} must read the built-in role",
            f.tenant
        );
        assert_eq!(
            try_delete_if_unused(&f.db, &ctx, ADMIN_ROLE_ID).await?,
            0,
            "tenant {} deleted the built-in role",
            f.tenant
        );
    }
    Ok(())
}
