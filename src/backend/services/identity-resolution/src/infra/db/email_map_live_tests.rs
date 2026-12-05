use super::seed_repo;
use super::test_fixture::fixture_or_skip;
use crate::domain::seed::{NormalizedEmail, casefold_email};

type TestResult = anyhow::Result<()>;

#[tokio::test]
async fn an_address_is_owned_by_the_latest_person_to_state_it() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let shared = format!("shared.{}@emailmap.test", f.tenant.simple());
    let leaver = f
        .person(&format!("leaver.{}@emailmap.test", f.tenant.simple()))
        .await?;
    let joiner = f
        .person(&format!("joiner.{}@emailmap.test", f.tenant.simple()))
        .await?;
    f.observed_at(joiner, "email", &shared, 60).await?;
    f.observed_at(leaver, "email", &shared, 86_400).await?;

    let map = seed_repo::latest_email_to_person(&f.db, &f.service_ctx()?).await?;

    assert_eq!(
        map.get(&casefold_email(&shared)),
        Some(&joiner),
        "the address must be owned by the person who stated it last"
    );
    Ok(())
}

#[tokio::test]
async fn an_address_is_keyed_in_lower_case() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let stated = format!("Ivan.Petrov.{}@EmailMap.test", f.tenant.simple());
    let person = f.person(&stated).await?;

    let map = seed_repo::latest_email_to_person(&f.db, &f.service_ctx()?).await?;

    let keys: Vec<&str> = map.keys().map(NormalizedEmail::as_str).collect();
    assert_eq!(
        map.get(&casefold_email(&stated)),
        Some(&person),
        "callers look the address up lowercased, so that is the key that must exist"
    );
    assert!(
        keys.contains(&stated.to_lowercase().as_str()) && !keys.contains(&stated.as_str()),
        "keeping the case the source stated would give the same address two keys"
    );
    Ok(())
}

#[tokio::test]
async fn another_tenants_address_is_absent_from_this_tenants_map() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let other = f.in_another_tenant();
    let addr = format!("elsewhere.{}@emailmap.test", other.tenant.simple());
    let ours = format!("ours.{}@emailmap.test", f.tenant.simple());
    other.person(&addr).await?;
    let mine = f.person(&ours).await?;

    let map = seed_repo::latest_email_to_person(&f.db, &f.service_ctx()?).await?;

    assert!(
        !map.contains_key(&casefold_email(&addr)),
        "the map stops at the tenant that asked for it"
    );
    assert_eq!(
        map.get(&casefold_email(&ours)),
        Some(&mine),
        "while this tenant's own address is in it"
    );
    Ok(())
}

#[tokio::test]
async fn an_address_the_source_left_blank_is_not_a_key() -> TestResult {
    let Some(f) = fixture_or_skip().await? else {
        return Ok(());
    };
    let addr = format!("blank.{}@emailmap.test", f.tenant.simple());
    let person = f.person(&addr).await?;
    f.observed(person, "email", "").await?;

    let map = seed_repo::latest_email_to_person(&f.db, &f.service_ctx()?).await?;

    assert!(
        !map.contains_key(&casefold_email("")),
        "a blank address is an absent value, not an identity every blank row shares"
    );
    assert_eq!(
        map.get(&casefold_email(&addr)),
        Some(&person),
        "the blank row must not displace the address the person does hold"
    );
    Ok(())
}
