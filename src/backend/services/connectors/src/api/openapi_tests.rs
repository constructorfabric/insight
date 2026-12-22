use super::openapi_document;

#[test]
fn openapi_document_preserves_the_moved_operations() -> anyhow::Result<()> {
    let json = serde_json::to_value(openapi_document()?)?;
    assert_eq!(json["info"]["title"], "Connectors API");
    assert_eq!(json["info"]["version"], "1.0.0");

    let paths = json["paths"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("paths object missing"))?;
    assert_eq!(paths.len(), 9);
    for (path, operation_id) in [
        (
            "/v1/connector-health",
            "analytics_api.connector_health.summary",
        ),
        (
            "/v1/connector-health/{connector}/syncs",
            "analytics_api.connector_health.syncs",
        ),
    ] {
        assert_eq!(paths[path]["get"]["operationId"], operation_id, "{path}");
        assert_eq!(
            paths[path]["get"]["security"],
            serde_json::json!([{ "bearerAuth": [] }]),
            "{path}"
        );
    }

    for method in ["get", "put", "delete"] {
        assert_eq!(
            paths["/v1/connectors/{connector}/{source_id}/schedule"][method]["operationId"],
            format!("connectors_api.schedules.{method}"),
            "{method}"
        );
    }
    let suspension = &paths["/v1/connectors/{connector}/{source_id}/schedule/suspension"]["put"];
    assert_eq!(
        suspension["operationId"],
        "connectors_api.schedules.put_suspension"
    );
    assert_eq!(
        suspension["security"],
        serde_json::json!([{ "bearerAuth": [] }])
    );

    assert!(
        suspension["parameters"]
            .as_array()
            .is_some_and(|parameters| {
                parameters.iter().any(|parameter| {
                    parameter["name"] == "If-Match"
                        && parameter["in"] == "header"
                        && parameter["required"] == true
                })
            })
    );
    for status in ["200", "202", "409", "412", "428", "503"] {
        assert!(suspension["responses"][status].is_object());
    }

    let schemas = json["components"]["schemas"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("component schemas missing"))?;
    for expected in [
        "AppliedSchedule",
        "ConnectorHealth",
        "ConnectorHealthResponse",
        "ScheduleOrigin",
        "SuspensionRequest",
        "SuspensionState",
        "SyncFact",
        "SyncHistoryResponse",
    ] {
        assert!(schemas.contains_key(expected), "missing schema {expected}");
    }
    let response = &schemas["ScheduleResponse"]["properties"];
    {
        let name = "next_reconcile_at";
        assert_eq!(response[name]["format"], "date-time", "{name}");
        assert_eq!(
            response[name]["type"],
            serde_json::json!(["string", "null"]),
            "{name}"
        );
    }
    assert_eq!(
        response["reconcile_interval_secs"]["type"],
        serde_json::json!(["integer", "null"])
    );
    assert!(response.get("next_attempt_at").is_none());
    assert_eq!(
        schemas["ScheduleStatus"]["enum"],
        serde_json::json!(["applied", "pending", "inherited", "paused"])
    );
    Ok(())
}

#[test]
fn every_source_id_of_a_request_states_the_rule_of_the_shared_vectors() -> anyhow::Result<()> {
    #[derive(Debug, serde::Deserialize)]
    struct Vector {
        case: String,
        source_id: String,
        valid: bool,
    }
    let vectors: Vec<Vector> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../ingestion/reconcile-connectors/testdata/source-ids.json"
    )))?;
    let json = serde_json::to_value(openapi_document()?)?;
    let mut schemas =
        vec![json["components"]["schemas"]["CreateRequest"]["properties"]["source_id"].clone()];
    for operation in json["paths"]
        .as_object()
        .into_iter()
        .flat_map(|paths| paths.values())
        .filter_map(serde_json::Value::as_object)
        .flat_map(|operations| operations.values())
    {
        let parameters = operation["parameters"].as_array().into_iter().flatten();
        for parameter in parameters.filter(|parameter| parameter["name"] == "source_id") {
            schemas.push(parameter["schema"].clone());
        }
    }

    assert_eq!(schemas.len(), 12);
    for schema in &schemas {
        let pattern = schema["pattern"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("no pattern: {schema}"))?;
        let pattern = regex::Regex::new(pattern)?;
        let most = schema["maxLength"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("no maxLength: {schema}"))?;
        for vector in &vectors {
            let chars = u64::try_from(vector.source_id.chars().count())?;
            let accepted = pattern.is_match(&vector.source_id) && chars <= most;
            assert_eq!(accepted, vector.valid, "{}: {schema}", vector.case);
        }
    }
    Ok(())
}

#[test]
fn openapi_registers_admin_sync_actions() -> anyhow::Result<()> {
    let paths = serde_json::to_value(super::openapi_document()?)?["paths"].clone();
    for (path, operation_id) in [
        (
            "/v1/connectors/{connector}/{source_id}/syncs",
            "connectors_api.sync.start",
        ),
        (
            "/v1/connectors/{connector}/{source_id}/syncs/{run_id}/cancel",
            "connectors_api.sync.cancel",
        ),
    ] {
        let operation = &paths[path]["post"];
        assert_eq!(operation["operationId"], operation_id);
        assert!(operation["responses"]["202"].is_object());
        assert_eq!(
            operation["security"],
            serde_json::json!([{ "bearerAuth": [] }])
        );
    }

    Ok(())
}

#[test]
fn openapi_registers_the_connector_catalog() -> anyhow::Result<()> {
    let json = serde_json::to_value(super::openapi_document()?)?;
    let operation = &json["paths"]["/v1/connector-catalog"]["get"];

    assert_eq!(operation["operationId"], "connectors_api.catalog.list");
    assert_eq!(
        operation["security"],
        serde_json::json!([{ "bearerAuth": [] }])
    );
    assert_eq!(
        operation["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ConnectorCatalog"
    );
    assert_eq!(
        json["components"]["schemas"]["FieldType"]["enum"],
        serde_json::json!(["string", "integer", "boolean", "array"])
    );
    Ok(())
}

#[test]
fn openapi_document_names_the_connector_instance_operations() -> anyhow::Result<()> {
    let json = serde_json::to_value(openapi_document()?)?;
    for (method, path, operation) in [
        ("get", "/v1/connectors", "list"),
        ("post", "/v1/connectors", "create"),
        ("get", "/v1/connectors/{connector}/{source_id}", "get"),
        ("patch", "/v1/connectors/{connector}/{source_id}", "update"),
        ("delete", "/v1/connectors/{connector}/{source_id}", "delete"),
    ] {
        assert_eq!(
            json["paths"][path][method]["operationId"],
            format!("connectors_api.instances.{operation}"),
            "{method} {path}"
        );
    }
    Ok(())
}

struct NoGearConfig;

impl toolkit::ConfigProvider for NoGearConfig {
    fn get_gear_config(&self, _gear_name: &str) -> Option<&serde_json::Value> {
        None
    }
}

#[tokio::test]
async fn schema_names_do_not_collide_with_the_authz_resolver_schemas() -> anyhow::Result<()> {
    const AUTHZ_RESOLVER: &str = "authz-resolver";

    let registry = toolkit::GearRegistry::discover_and_build()?;
    let entry = registry
        .gears()
        .iter()
        .find(|entry| entry.name() == AUTHZ_RESOLVER)
        .ok_or_else(|| anyhow::anyhow!("the host does not link {AUTHZ_RESOLVER}"))?;
    let rest = entry
        .caps()
        .query::<toolkit::registry::RestApiCap>()
        .ok_or_else(|| anyhow::anyhow!("{AUTHZ_RESOLVER} has no REST capability"))?;
    let gear = registry
        .get_gear(AUTHZ_RESOLVER)
        .ok_or_else(|| anyhow::anyhow!("{AUTHZ_RESOLVER} has no gear"))?;
    let ctx = toolkit::GearCtx::new(
        AUTHZ_RESOLVER,
        uuid::Uuid::nil(),
        std::sync::Arc::new(NoGearConfig),
        std::sync::Arc::new(toolkit::ClientHub::default()),
        tokio_util::sync::CancellationToken::new(),
    );
    gear.init(&ctx).await?;

    let openapi = toolkit::api::OpenApiRegistryImpl::new();
    let router = rest.register_rest(&ctx, axum::Router::new(), &openapi)?;
    let _ = super::build_operations(router, &openapi);
    Ok(())
}
