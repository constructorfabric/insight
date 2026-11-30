use super::openapi_document;

#[test]
fn openapi_document_preserves_the_moved_operations() -> anyhow::Result<()> {
    let json = serde_json::to_value(openapi_document()?)?;
    assert_eq!(json["info"]["title"], "Connectors API");
    assert_eq!(json["info"]["version"], "1.0.0");

    let paths = json["paths"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("paths object missing"))?;
    assert_eq!(paths.len(), 5);
    for (path, operation_id) in [
        (
            "/v1/connector-health",
            "analytics_api.connector_health.summary",
        ),
        (
            "/v1/connector-health/{connector}/syncs",
            "analytics_api.connector_health.syncs",
        ),
        (
            "/v1/ingestion/intensity",
            "analytics_api.ingestion.intensity",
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
        "Grain",
        "IngestionIntensityResponse",
        "IngestionPoint",
        "ScheduleOrigin",
        "SuspensionRequest",
        "SuspensionState",
        "Series",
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
