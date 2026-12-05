use uuid::Uuid;

use super::roles_repo::{InsertRoleError, insert_role, try_delete_if_unused};
use super::test_fixture::fixture_or_skip;

type TestResult = anyhow::Result<()>;

#[tokio::test]
async fn an_insert_that_loses_the_name_to_another_role_reports_the_name_taken() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let name = format!("auditor-{}", Uuid::now_v7().simple());
    let first = Uuid::now_v7();
    insert_role(&f.db, first, &name).await?;

    let second = insert_role(&f.db, Uuid::now_v7(), &name).await;

    try_delete_if_unused(&f.db, first).await?;
    assert!(
        matches!(second, Err(InsertRoleError::NameTaken)),
        "a second role of one name must report the name taken: {second:?}"
    );
    Ok(())
}
