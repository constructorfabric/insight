use super::seed_repo;
use super::test_fixture::fixture_or_skip;

type TestResult = anyhow::Result<()>;

#[tokio::test]
async fn the_latest_address_of_a_person_is_the_journal_claim() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let old = format!("old.{}@example.com", f.tenant.simple());
    let new = format!("new.{}@example.com", f.tenant.simple());
    let person = uuid::Uuid::now_v7();
    f.observed_at(person, "email", &old, 60).await?;
    f.observed_at(person, "email", &new, 0).await?;

    let claims = seed_repo::journal_emails(&f.db, &f.service_ctx()?).await?;

    assert_eq!(claims, vec![(new, person)]);
    Ok(())
}

#[tokio::test]
async fn a_cleared_address_is_no_journal_claim() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let addr = format!("cleared.{}@example.com", f.tenant.simple());
    let person = uuid::Uuid::now_v7();
    f.observed_at(person, "email", &addr, 60).await?;
    f.observed_at(person, "email", "", 0).await?;

    let claims = seed_repo::journal_emails(&f.db, &f.service_ctx()?).await?;

    assert!(claims.is_empty(), "{claims:?}");
    Ok(())
}
