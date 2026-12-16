pub mod error;
pub mod handlers;
mod token_login;

use std::sync::Arc;

use axum::http::StatusCode;
use axum::{Extension, Router};
use toolkit::api::{OpenApiInfo, OpenApiRegistry, OpenApiRegistryImpl, OperationBuilder};

use crate::config::AuthenticatorConfig;
use crate::identity::PersonResolver;
use crate::issuers::IssuerSelector;
use crate::jwt::KeyStore;
use crate::mcp_oauth::McpOAuthStore;
use crate::service_token::ServiceRegistry;
use crate::session::SessionManager;

pub struct AppState {
    pub cfg: AuthenticatorConfig,
    pub sessions: SessionManager,
    pub keystore: Arc<KeyStore>,
    pub oidc: IssuerSelector,
    pub resolver: Arc<dyn PersonResolver>,
    pub service_registry: ServiceRegistry,
    pub authn_client: Arc<dyn authenticator_sdk::AuthenticatorClientV1>,
    pub audit: insight_audit::Emitter,
    pub mcp_oauth: McpOAuthStore,
    pub api_tokens_db: sea_orm::DatabaseConnection,
    pub api_token_lookup_slots: tokio::sync::Semaphore,
}

#[cfg(test)]
const UNREACHABLE_TEST_DATABASE_URL: &str = "mysql://u:p@127.0.0.1:1/authenticator";

#[cfg(test)]
impl AppState {
    pub(crate) async fn for_test(
        redis_url: &str,
        identity_url: &str,
        cfg: AuthenticatorConfig,
        audit: insight_audit::Emitter,
        api_tokens_db: Option<sea_orm::DatabaseConnection>,
    ) -> Result<Arc<Self>, Box<dyn std::error::Error>> {
        use p256::elliptic_curve::Generate as _;
        use p256::pkcs8::{EncodePrivateKey as _, LineEnding};

        let pem = p256::SecretKey::generate().to_pkcs8_pem(LineEnding::LF)?;
        let keystore = Arc::new(KeyStore::from_pem_for_test(&pem)?);
        let sessions = SessionManager::connect(redis_url).await?;
        let resolver = Arc::new(crate::identity::IdentityPersonResolver::new(
            identity_url,
            keystore.clone(),
            cfg.gateway_issuer.clone(),
            cfg.jwt_audience.clone(),
        )?);

        Ok(Arc::new(Self {
            oidc: IssuerSelector::build(&cfg)?,
            service_registry: ServiceRegistry::build(&cfg.service_tokens)?,
            authn_client: Arc::new(crate::local_client::LocalClient::new(sessions.clone())),
            mcp_oauth: McpOAuthStore::connect(redis_url).await?,
            cfg,
            sessions,
            keystore,
            resolver,
            audit,
            api_tokens_db: match api_tokens_db {
                Some(db) => db,
                None => crate::api_tokens::db::connect_lazy(UNREACHABLE_TEST_DATABASE_URL).await?,
            },
            api_token_lookup_slots: tokio::sync::Semaphore::new(8),
        }))
    }
}

pub fn register_routes(
    host_router: Router,
    openapi: &dyn OpenApiRegistry,
    state: Arc<AppState>,
) -> Router {
    let api = build_operations(Router::new(), openapi)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::csrf::middleware,
        ))
        .layer(Extension(state))
        .layer(insight_http_metrics::ServerMetricsLayer::new(
            "authenticator",
        ))
        .layer(insight_log_context::LogContextLayer::new());
    host_router.merge(api)
}

#[cfg(test)]
mod log_context_tests;
#[cfg(test)]
mod log_leak_tests;
#[cfg(test)]
mod suspension_tests;
#[cfg(test)]
mod tenant_settings_tests;
#[cfg(test)]
pub(crate) mod test_support;

fn build_operations(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    let router = register_auth_routes(router, openapi);
    let router = register_token_login_route(router, openapi);
    let router = register_mcp_oauth_routes(router, openapi);
    let router = register_session_routes(router, openapi);
    let router = register_api_token_routes(router, openapi);
    let router = register_internal_routes(router, openapi);
    register_well_known_routes(router, openapi)
}

fn register_mcp_oauth_routes(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    let mut router = router;

    router = OperationBuilder::post("/auth/oauth/register")
        .operation_id("authenticator.mcp_oauth.register")
        .summary("Register a public MCP OAuth client")
        .tag("mcp-oauth")
        .anonymous()
        .exposed()
        .text_response(StatusCode::CREATED, "Registered client", "application/json")
        .handler(crate::mcp_oauth::handlers::register_client)
        .register(router, openapi);

    router = OperationBuilder::get("/auth/oauth/authorize")
        .operation_id("authenticator.mcp_oauth.authorize")
        .summary("Authorize an MCP client with code and PKCE")
        .tag("mcp-oauth")
        .anonymous()
        .exposed()
        .text_response(StatusCode::OK, "Authorization confirmation", "text/html")
        .handler(crate::mcp_oauth::handlers::authorize)
        .register(router, openapi);

    router = OperationBuilder::post("/auth/oauth/decision")
        .operation_id("authenticator.mcp_oauth.decision")
        .summary("Approve or deny a pending MCP authorization")
        .tag("mcp-oauth")
        .anonymous()
        .exposed()
        .text_response(StatusCode::OK, "Client redirect", "application/json")
        .handler(crate::mcp_oauth::handlers::decide)
        .register(router, openapi);

    router = OperationBuilder::post("/auth/oauth/token")
        .operation_id("authenticator.mcp_oauth.token")
        .summary("Exchange an authorization code or refresh token")
        .tag("mcp-oauth")
        .anonymous()
        .exposed()
        .text_response(StatusCode::OK, "OAuth token response", "application/json")
        .handler(crate::mcp_oauth::handlers::token)
        .register(router, openapi);

    OperationBuilder::post("/auth/oauth/revoke")
        .operation_id("authenticator.mcp_oauth.revoke")
        .summary("Revoke an MCP refresh token")
        .tag("mcp-oauth")
        .anonymous()
        .exposed()
        .no_content_response(StatusCode::OK, "Token revoked")
        .handler(crate::mcp_oauth::handlers::revoke)
        .register(router, openapi)
}

fn register_auth_routes(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    let mut router = router;

    router = OperationBuilder::get("/auth/login")
        .operation_id("authenticator.login")
        .summary("Start the OIDC code+PKCE login flow (the request Host selects the issuer)")
        .tag("auth")
        .anonymous()
        .exposed()
        .no_content_response(StatusCode::FOUND, "Redirect to the IdP authorize endpoint")
        .error_403(openapi)
        .handler(handlers::login)
        .register(router, openapi);

    router = OperationBuilder::get("/auth/callback")
        .operation_id("authenticator.callback")
        .summary("Complete login: exchange the code and set the session cookie")
        .tag("auth")
        .anonymous()
        .exposed()
        .no_content_response(
            StatusCode::FOUND,
            "Redirect to the SPA: with the session cookie set on success, or \
             with `auth_error=<reason>` (state_expired, idp_error, \
             invalid_callback, exchange_failed, access_denied) on a failed \
             login so the SPA can restart the flow",
        )
        .handler(handlers::callback)
        .register(router, openapi);

    router = OperationBuilder::get("/auth/csrf")
        .operation_id("authenticator.csrf")
        .summary("Issue the CSRF token bound to the current session")
        .tag("auth")
        .anonymous()
        .exposed()
        .text_response(StatusCode::OK, "CSRF token", "application/json")
        .error_401(openapi)
        .handler(handlers::csrf)
        .register(router, openapi);

    router = OperationBuilder::get("/auth/me")
        .operation_id("authenticator.me")
        .summary("Current session summary for the SPA")
        .tag("auth")
        .anonymous()
        .exposed()
        .text_response(StatusCode::OK, "Session summary", "application/json")
        .error_401(openapi)
        .handler(handlers::me)
        .register(router, openapi);

    router = OperationBuilder::post("/auth/refresh")
        .operation_id("authenticator.refresh")
        .summary("Rotate the session cookie and extend the session (grace-tolerant)")
        .tag("auth")
        .anonymous()
        .exposed()
        .text_response(
            StatusCode::OK,
            "{expires_at, refresh_at} + re-issued cookie",
            "application/json",
        )
        .error_401(openapi)
        .handler(handlers::refresh)
        .register(router, openapi);

    router = OperationBuilder::post("/auth/oidc/back-channel-logout")
        .operation_id("authenticator.back_channel_logout")
        .summary("Receive IdP back-channel logout tokens (OIDC BCL 1.0)")
        .tag("auth")
        .anonymous()
        .exposed()
        .no_content_response(StatusCode::OK, "Logout processed (or idempotent replay)")
        .error_400(openapi)
        .handler(handlers::back_channel_logout)
        .register(router, openapi);

    OperationBuilder::post("/auth/logout")
        .operation_id("authenticator.logout")
        .summary("Revoke the session, clear the cookie, return the RP-logout URL")
        .tag("auth")
        .anonymous()
        .exposed()
        .text_response(StatusCode::OK, "RP-logout URL", "application/json")
        .handler(handlers::logout)
        .register(router, openapi)
}

fn register_token_login_route(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::post("/auth/token-login")
        .operation_id("authenticator.token_login")
        .summary(
            "Sign in with a personal API token of an admin and set the session cookie \
             (served only when token_login_enabled)",
        )
        .tag("auth")
        .anonymous()
        .exposed()
        .no_content_response(StatusCode::NO_CONTENT, "Session cookie set")
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_503(openapi)
        .handler(token_login::token_login)
        .register(router, openapi)
}

fn register_session_routes(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    let mut router = router;

    router = OperationBuilder::get("/auth/sessions")
        .operation_id("authenticator.sessions.list")
        .summary("List the current user's active sessions")
        .tag("auth")
        .anonymous()
        .exposed()
        .text_response(StatusCode::OK, "Active sessions", "application/json")
        .error_401(openapi)
        .handler(handlers::sessions_list)
        .register(router, openapi);

    router = OperationBuilder::delete("/auth/sessions/{session_id}")
        .operation_id("authenticator.sessions.revoke")
        .summary("Revoke one of the current user's sessions")
        .tag("auth")
        .anonymous()
        .exposed()
        .text_response(StatusCode::OK, "Revocation result", "application/json")
        .error_401(openapi)
        .error_404(openapi)
        .handler(handlers::sessions_revoke_one)
        .register(router, openapi);

    router = OperationBuilder::delete("/auth/sessions")
        .operation_id("authenticator.sessions.revoke_all")
        .summary("Revoke all sessions of the current user (log out everywhere)")
        .tag("auth")
        .anonymous()
        .exposed()
        .text_response(StatusCode::OK, "Revocation result", "application/json")
        .error_401(openapi)
        .handler(handlers::sessions_revoke_all)
        .register(router, openapi);

    router = OperationBuilder::delete("/auth/admin/users/{person_id}/sessions")
        .operation_id("authenticator.sessions.admin_revoke_by_user")
        .summary("Revoke every session of a user (admin/service, gateway-JWT authenticated)")
        .tag("auth")
        .authenticated()
        .no_license_required()
        .text_response(StatusCode::OK, "Revocation result", "application/json")
        .error_401(openapi)
        .error_403(openapi)
        .handler(handlers::admin_revoke_user_sessions)
        .register(router, openapi);

    router
}

fn register_api_token_routes(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    use crate::api_tokens::api;

    let mut router = router;

    router = OperationBuilder::get("/v1/api-tokens")
        .operation_id("authenticator.api_tokens.list")
        .summary("The caller's personal API tokens")
        .tag("api-tokens")
        .authenticated()
        .no_license_required()
        .query_param_typed(
            "limit",
            false,
            "Tokens on one page, also spelled `$top`; default and maximum: the gears `max_top` (1000)",
            "integer",
        )
        .query_param(
            "cursor",
            false,
            "`page_info.next_cursor` of the previous page, also spelled `$skiptoken`",
        )
        .json_response_with_schema::<toolkit_odata::Page<api::ApiTokenEntry>>(
            openapi,
            StatusCode::OK,
            "The tokens of the caller, expired ones included, newest first; never the token itself",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_500(openapi)
        .handler(api::list_api_tokens)
        .register(router, openapi);

    router = OperationBuilder::post("/v1/api-tokens")
        .operation_id("authenticator.api_tokens.create")
        .summary("Create a personal API token for the caller")
        .tag("api-tokens")
        .authenticated()
        .no_license_required()
        .json_request::<api::ApiTokenRequest>(openapi, "The token's label and lifetime")
        .json_response_with_schema::<api::CreatedApiToken>(
            openapi,
            StatusCode::CREATED,
            "The token, shown this once",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_415(openapi)
        .error_500(openapi)
        .handler(api::create_api_token)
        .register(router, openapi);

    router = OperationBuilder::get("/v1/api-tokens/{token_id}")
        .operation_id("authenticator.api_tokens.get")
        .summary("One personal API token of the caller")
        .tag("api-tokens")
        .authenticated()
        .no_license_required()
        .path_param("token_id", "Token id from the list")
        .json_response_with_schema::<api::ApiTokenEntry>(openapi, StatusCode::OK, "The token")
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_500(openapi)
        .handler(api::get_api_token)
        .register(router, openapi);

    OperationBuilder::post("/v1/api-tokens/{token_id}/revoke")
        .operation_id("authenticator.api_tokens.revoke")
        .summary("Revoke and delete a personal API token of the caller")
        .tag("api-tokens")
        .authenticated()
        .no_license_required()
        .path_param("token_id", "Token id from the list")
        .json_request::<api::RevokeApiTokenRequest>(openapi, "Why the token is revoked")
        .no_content_response(
            StatusCode::NO_CONTENT,
            "The token is deleted, or the caller has no token with this id",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_415(openapi)
        .error_500(openapi)
        .handler(api::revoke_api_token)
        .register(router, openapi)
}

fn register_internal_routes(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    let router = OperationBuilder::get("/internal/api-token/authz")
        .operation_id("authenticator.api_token_authz")
        .summary("Exchange a personal API token for a gateway JWT")
        .tag("internal")
        .anonymous()
        .exposed()
        .query_param(
            "resource",
            false,
            "`/mcp/v3` to get an MCP access token for that resource; absent for the gateway JWT",
        )
        .query_param(
            "scope",
            false,
            "The token scope the route needs: `sql:read`, `v3:api` or `v3:data-write` for the gateway JWT, `v3:mcp` with a resource. Absent means `sql:read`, or `v3:mcp` with a resource",
        )
        .no_content_response(StatusCode::OK, "JWT in X-Gateway-Jwt, its tenant in X-Gateway-Tenant")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_503(openapi)
        .handler(handlers::api_token_authz)
        .register(router, openapi);

    OperationBuilder::get("/internal/authz")
        .operation_id("authenticator.authz")
        .summary("Exchange the session cookie for the linked gateway JWT")
        .tag("internal")
        .anonymous()
        .exposed()
        .no_content_response(
            StatusCode::OK,
            "JWT in X-Gateway-Jwt, its tenant in X-Gateway-Tenant",
        )
        .error_401(openapi)
        .handler(handlers::authz)
        .register(router, openapi)
}

fn register_well_known_routes(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    let router = OperationBuilder::get("/.well-known/openid-configuration")
        .operation_id("authenticator.openid_configuration")
        .summary("OIDC discovery document (issuer + jwks_uri) for downstream verifiers")
        .tag("internal")
        .anonymous()
        .exposed()
        .text_response(
            StatusCode::OK,
            "OIDC discovery document",
            "application/json",
        )
        .handler(handlers::openid_configuration)
        .register(router, openapi);

    let router = OperationBuilder::get("/.well-known/jwks.json")
        .operation_id("authenticator.jwks")
        .summary("Public JWKS for gateway-JWT verification")
        .tag("internal")
        .anonymous()
        .exposed()
        .text_response(StatusCode::OK, "JWKS document", "application/json")
        .handler(handlers::jwks)
        .register(router, openapi);

    let router = OperationBuilder::get("/.well-known/oauth-authorization-server")
        .operation_id("authenticator.mcp_oauth.metadata")
        .summary("OAuth authorization server metadata for MCP clients")
        .tag("mcp-oauth")
        .anonymous()
        .exposed()
        .text_response(
            StatusCode::OK,
            "Authorization server metadata",
            "application/json",
        )
        .handler(crate::mcp_oauth::handlers::authorization_server_metadata)
        .register(router, openapi);

    let router = OperationBuilder::get("/.well-known/oauth-protected-resource")
        .operation_id("authenticator.mcp_oauth.protected_resource")
        .summary("Protected resource metadata for the MCP endpoint")
        .tag("mcp-oauth")
        .anonymous()
        .exposed()
        .text_response(
            StatusCode::OK,
            "Protected resource metadata",
            "application/json",
        )
        .handler(crate::mcp_oauth::handlers::protected_resource_metadata)
        .register(router, openapi);

    let router = OperationBuilder::get("/.well-known/oauth-protected-resource/mcp")
        .operation_id("authenticator.mcp_oauth.protected_resource_mcp")
        .summary("Path-specific protected resource metadata for the MCP endpoint")
        .tag("mcp-oauth")
        .anonymous()
        .exposed()
        .text_response(
            StatusCode::OK,
            "Protected resource metadata",
            "application/json",
        )
        .handler(crate::mcp_oauth::handlers::protected_resource_metadata)
        .register(router, openapi);

    OperationBuilder::get("/.well-known/oauth-protected-resource/mcp/v3")
        .operation_id("authenticator.mcp_oauth.protected_resource_mcp_v3")
        .summary("Protected resource metadata for the custom-surface MCP endpoint")
        .tag("mcp-oauth")
        .anonymous()
        .exposed()
        .text_response(
            StatusCode::OK,
            "Protected resource metadata",
            "application/json",
        )
        .handler(crate::mcp_oauth::handlers::protected_resource_metadata)
        .register(router, openapi)
}

fn openapi_info() -> OpenApiInfo {
    OpenApiInfo {
        title: "Authenticator API".to_owned(),
        version: "1.0.0".to_owned(),
        description: Some(
            "OIDC login, opaque sessions, and the cookie-to-JWT exchange behind \
             the nginx gateway (the BFF / token-handler pattern). The gateway \
             proxies /auth/* to this service and calls /internal/authz as its \
             auth_request target; /.well-known/* serves the discovery document \
             and JWKS downstream verifiers consume."
                .to_owned(),
        ),
        servers: Vec::new(),
    }
}

pub fn openapi_document() -> anyhow::Result<utoipa::openapi::OpenApi> {
    let openapi = OpenApiRegistryImpl::new();
    let _ = build_operations(Router::new(), &openapi);
    openapi
        .build_openapi(&openapi_info())
        .map_err(|e| anyhow::anyhow!("failed to build authenticator OpenAPI document: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_operations_registers_the_full_table_without_state() {
        let openapi = OpenApiRegistryImpl::new();
        let _router: Router = build_operations(Router::new(), &openapi);
    }
}
