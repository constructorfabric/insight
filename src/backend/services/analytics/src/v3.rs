//! Insight v3 Core: the `insight-v3-core` gear. The analytics binary runs it as a second
//! gear that is off until its config section enables it.

mod api;
mod chat;
mod config;
mod domain;
mod gear;
pub mod host;
mod mcp;
mod migration;
mod store;

#[cfg(test)]
mod window_live_tests;

#[cfg(test)]
mod tenant_scope_live_tests;

#[cfg(test)]
mod composite_live_tests;

#[cfg(test)]
mod top_live_tests;

#[cfg(test)]
mod live_mariadb;

#[cfg(test)]
mod folders_live_tests;

#[cfg(test)]
mod tags_live_tests;

#[cfg(test)]
mod pins_live_tests;

#[cfg(test)]
mod duplicate_live_tests;

#[cfg(test)]
mod updated_at_live_tests;

#[cfg(test)]
mod definition_ids_live_tests;

#[cfg(test)]
mod ownership_live_tests;

#[cfg(test)]
mod withdrawal_race_live_tests;

#[cfg(test)]
mod tenant_live_tests;

#[cfg(test)]
mod personal_metrics_live_tests;

#[cfg(test)]
mod personal_values_live_tests;

pub use gear::{check_config, run_migrate};

/// Build the `OpenAPI` document offline, from the route table.
///
/// # Errors
/// Returns an error when the document cannot be built.
pub fn openapi_document() -> anyhow::Result<utoipa::openapi::OpenApi> {
    api::openapi_document()
}

/// Build the route table offline so a host can check it beside its own routes.
#[cfg(test)]
pub mod test_support {
    /// Register every route under `prefix` on `router`, with state that reaches no store.
    ///
    /// # Errors
    /// Returns an error when the offline state cannot be built.
    pub fn offline_routes(
        prefix: &str,
        router: axum::Router,
        openapi: &dyn toolkit::api::OpenApiRegistry,
    ) -> anyhow::Result<axum::Router> {
        Ok(crate::v3::api::register_routes_under(
            prefix,
            router,
            openapi,
            crate::v3::api::offline_state()?,
            crate::v3::api::admission::IngestAdmission::new(),
        ))
    }

    /// The v3 MCP tools, with state that reaches no store.
    ///
    /// # Errors
    /// Returns an error when the offline state cannot be built.
    pub fn offline_mcp_tools() -> anyhow::Result<std::sync::Arc<dyn insight_mcp::ToolSet>> {
        let state = crate::v3::api::offline_state()?;
        Ok(std::sync::Arc::new(
            crate::v3::mcp::tools::CustomSurfaces::new(state),
        ))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn committed_openapi_document_is_current() -> anyhow::Result<()> {
        let doc = super::api::openapi_document()?;
        insight_openapi::check_committed_printed_by(
            &doc,
            env!("CARGO_MANIFEST_DIR"),
            "analytics/openapi-v3.json",
            "analytics -- openapi-v3",
        )?;
        Ok(())
    }
}
