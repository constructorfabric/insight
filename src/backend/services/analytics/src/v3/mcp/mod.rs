pub(crate) mod alerts;
pub(crate) mod records;
pub(crate) mod tools;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn router(
    issuer: &insight_mcp::test_support::Issuer,
    surfaces: tools::CustomSurfaces,
) -> axum::Router {
    let server = insight_mcp::McpServer::new(vec![std::sync::Arc::new(surfaces)]);

    insight_mcp::router(
        &issuer.verifier(),
        &server,
        &tokio_util::sync::CancellationToken::new(),
    )
}
