use super::*;
use crate::api::http_live_tests::spawn_identity_me;
use crate::infra::identity::ADMIN_ROLE_ID;

async fn admin_app(db: &DatabaseConnection, tenant: Uuid) -> TestResult<Router> {
    let identity = spawn_identity_me(&[ADMIN_ROLE_ID]).await?;
    Ok(app_with_identity(
        db.clone(),
        tenant,
        CALLER,
        identity,
        enabled_config(),
    ))
}

async fn send(db: &DatabaseConnection, tenant: Uuid, req: Request<Body>) -> TestResult<Response> {
    Ok(admin_app(db, tenant).await?.oneshot(req).await?)
}

async fn context_titles(db: &DatabaseConnection, tenant: Uuid) -> TestResult<Vec<Value>> {
    let resp = send(db, tenant, get("/v1/ai/context")?).await?;
    assert_eq!(resp.status(), StatusCode::OK, "tenant {tenant} lists");
    let items = body_json(resp).await?["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    Ok(items.iter().map(|item| item["title"].clone()).collect())
}

async fn create_context(
    db: &DatabaseConnection,
    tenant: Uuid,
    scope: &str,
    title: &str,
) -> TestResult<String> {
    let resp = send(
        db,
        tenant,
        json_req(
            "POST",
            "/v1/ai/context",
            &json!({ "scope": scope, "title": title, "body": "tenant A only" }),
        )?,
    )
    .await?;
    assert_eq!(resp.status(), StatusCode::CREATED, "seed {scope} entry");
    Ok(body_json(resp).await?["id"]
        .as_str()
        .ok_or("the created entry carries an id")?
        .to_owned())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn another_tenant_neither_sees_nor_changes_this_tenants_context_entries() -> TestResult {
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let person_entry = create_context(&db, tenant_a, "person", "A person note").await?;
    let tenant_entry = create_context(&db, tenant_a, "tenant", "A tenant note").await?;
    let before = context_titles(&db, tenant_a).await?;

    assert!(
        context_titles(&db, tenant_b).await?.is_empty(),
        "the same person in tenant B lists none of tenant A's entries"
    );
    for id in [&person_entry, &tenant_entry] {
        let path = format!("/v1/ai/context/{id}");
        let edit = json_req("PATCH", &path, &json!({ "title": "taken by B" }))?;
        for (verb, req) in [("PATCH", edit), ("DELETE", empty_req("DELETE", &path)?)] {
            let resp = send(&db, tenant_b, req).await?;
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "B {verb} {id}");
        }
    }

    assert_eq!(
        context_titles(&db, tenant_a).await?,
        before,
        "tenant A's entries stay as they were"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn another_tenant_neither_reads_nor_replaces_this_tenants_credential() -> TestResult {
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let stored = send(
        &db,
        tenant_a,
        json_req("PUT", "/v1/ai/credentials", &json!({ "token": TOKEN }))?,
    )
    .await?;
    assert_eq!(stored.status(), StatusCode::OK, "seed tenant A's key");

    let read = send(&db, tenant_b, get("/v1/ai/credentials")?).await?;
    assert_eq!(
        body_json(read).await?["configured"],
        false,
        "the same person in tenant B has no key"
    );
    let removed = send(&db, tenant_b, empty_req("DELETE", "/v1/ai/credentials")?).await?;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    let replaced = send(
        &db,
        tenant_b,
        json_req(
            "PUT",
            "/v1/ai/credentials",
            &json!({ "token": "sk-ant-tenant-b-key-bbbb" }),
        )?,
    )
    .await?;
    assert_eq!(replaced.status(), StatusCode::OK);

    let kept = body_json(send(&db, tenant_a, get("/v1/ai/credentials")?).await?).await?;
    assert_eq!(kept["configured"], true, "tenant A keeps its key");
    assert_eq!(kept["hint"], "wxyz", "tenant A's key is not replaced");
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn another_tenant_neither_reads_nor_resets_this_tenants_system_prompt() -> TestResult {
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let prompt = "Tenant A reads its metrics this way.";
    let saved = send(
        &db,
        tenant_a,
        json_req(
            "PUT",
            "/v1/ai/settings",
            &json!({ "system_prompt": prompt }),
        )?,
    )
    .await?;
    assert_eq!(saved.status(), StatusCode::OK, "seed tenant A's prompt");

    let read = body_json(send(&db, tenant_b, get("/v1/ai/settings")?).await?).await?;
    assert_eq!(
        read["is_default"], true,
        "tenant B reads the shipped prompt"
    );
    assert_ne!(read["system_prompt"], prompt);
    let reset = send(&db, tenant_b, empty_req("DELETE", "/v1/ai/settings")?).await?;
    assert_eq!(reset.status(), StatusCode::NO_CONTENT);
    let replaced = send(
        &db,
        tenant_b,
        json_req("PUT", "/v1/ai/settings", &json!({ "system_prompt": "B's" }))?,
    )
    .await?;
    assert_eq!(replaced.status(), StatusCode::OK);

    let kept = body_json(send(&db, tenant_a, get("/v1/ai/settings")?).await?).await?;
    assert_eq!(kept["is_default"], false, "tenant A keeps its prompt");
    assert_eq!(kept["system_prompt"], prompt);
    Ok(())
}
