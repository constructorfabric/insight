use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

pub const MCP_SCOPE: &str = "mcp:query";
pub const MCP_AUTHOR_SCOPE: &str = "mcp:author";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpResource {
    pub path: &'static str,
    pub scope: &'static str,
    pub personal_tokens: bool,
}

impl McpResource {
    pub fn url(&self, origin: &str) -> String {
        format!("{}{}", origin.trim_end_matches('/'), self.path)
    }
}

pub const MCP_RESOURCES: [McpResource; 2] = [
    McpResource {
        path: "/mcp",
        scope: MCP_SCOPE,
        personal_tokens: false,
    },
    McpResource {
        path: "/mcp/v3",
        scope: MCP_AUTHOR_SCOPE,
        personal_tokens: true,
    },
];

// INVARIANT: the MCP server of analytics (insight-mcp) derives the MCP audience from the Host the same way.
pub fn origin_for_host(public_url: &str, request_host: &str) -> Option<String> {
    let mut url = Url::parse(public_url).ok()?;
    let host = crate::issuers::normalize_host(request_host);
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    if !host.is_empty() {
        url.set_host(Some(&host)).ok()?;
    }
    Some(url.origin().ascii_serialization())
}

pub fn mcp_resource_for(origin: &str, resource: &str) -> Option<&'static McpResource> {
    MCP_RESOURCES
        .iter()
        .find(|candidate| candidate.url(origin) == resource)
}

pub(crate) fn personal_token_resource(origin: &str, path: &str) -> Option<&'static McpResource> {
    let url = format!("{}{path}", origin.trim_end_matches('/'));
    mcp_resource_for(origin, &url).filter(|resource| resource.personal_tokens)
}

pub fn mcp_scopes() -> [&'static str; MCP_RESOURCES.len()] {
    MCP_RESOURCES.map(|resource| resource.scope)
}
pub const GRANT_LIFETIME_SECONDS: u64 = 30 * 24 * 60 * 60;
pub const MAX_PARAMETER_LENGTH: usize = 2_048;
pub const MAX_REDIRECT_URIS: usize = 8;
pub const MAX_CLIENT_NAME_CHARS: usize = 100;

#[derive(Debug, Deserialize)]
pub struct ClientRegistrationRequest {
    pub client_name: Option<String>,
    pub redirect_uris: Vec<String>,
    #[serde(default)]
    pub grant_types: Vec<String>,
    #[serde(default)]
    pub response_types: Vec<String>,
    pub token_endpoint_auth_method: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RegisteredClient {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    pub grant_types: Vec<String>,
    pub response_types: Vec<String>,
    pub token_endpoint_auth_method: String,
}

#[derive(Debug, Deserialize)]
pub struct AuthorizeQuery {
    pub request_id: Option<String>,
    pub response_type: Option<String>,
    pub client_id: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_challenge: Option<String>,
    pub code_challenge_method: Option<String>,
    pub state: Option<String>,
    pub resource: Option<String>,
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PendingAuthorization {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub state: String,
    pub resource: String,
    pub scope: String,
}

#[derive(Debug, Deserialize)]
pub struct AuthorizationDecision {
    pub request_id: String,
    pub decision: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AuthorizationCodeGrant {
    pub client_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub session_id: String,
    pub resource: String,
    pub scope: String,
    pub expires_at: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RefreshGrant {
    pub client_id: String,
    pub grant_id: String,
    pub person_id: String,
    pub tenant_id: Uuid,
    pub resource: String,
    pub scope: String,
    pub expires_at: u64,
}

impl RefreshGrant {
    pub fn remaining_seconds(&self, now: u64) -> Option<u64> {
        let remaining = self.expires_at.saturating_sub(now);
        (remaining > 0).then_some(remaining)
    }
}

#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    pub grant_type: String,
    pub client_id: Option<String>,
    pub code: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_verifier: Option<String>,
    pub refresh_token: Option<String>,
    pub resource: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RevocationRequest {
    pub token: String,
}

#[derive(Debug, Serialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: &'static str,
    pub expires_in: u64,
    pub refresh_token: String,
    pub scope: String,
}

#[derive(Debug, Serialize)]
pub struct OAuthError {
    pub error: &'static str,
    pub error_description: String,
}

pub fn validated_registration(
    request: ClientRegistrationRequest,
    client_id: String,
) -> Result<RegisteredClient, &'static str> {
    if request.redirect_uris.is_empty() || request.redirect_uris.len() > MAX_REDIRECT_URIS {
        return Err("redirect_uris must contain between 1 and 8 entries");
    }
    if request
        .redirect_uris
        .iter()
        .any(|redirect_uri| !valid_redirect_uri(redirect_uri))
    {
        return Err("redirect_uris contains an unsupported URI");
    }
    if !request.grant_types.is_empty()
        && request
            .grant_types
            .iter()
            .any(|grant| !matches!(grant.as_str(), "authorization_code" | "refresh_token"))
    {
        return Err("only authorization_code and refresh_token grants are supported");
    }
    if !request.response_types.is_empty()
        && request
            .response_types
            .iter()
            .any(|response| response != "code")
    {
        return Err("only the code response type is supported");
    }
    if request
        .token_endpoint_auth_method
        .as_deref()
        .is_some_and(|method| method != "none")
    {
        return Err("only public clients using token_endpoint_auth_method=none are supported");
    }

    let client_name = request
        .client_name
        .unwrap_or_else(|| "MCP client".to_owned())
        .trim()
        .chars()
        .take(MAX_CLIENT_NAME_CHARS)
        .collect::<String>();
    if client_name.is_empty() {
        return Err("client_name must not be empty");
    }

    Ok(RegisteredClient {
        client_id,
        client_name,
        redirect_uris: request.redirect_uris,
        grant_types: vec!["authorization_code".to_owned(), "refresh_token".to_owned()],
        response_types: vec!["code".to_owned()],
        token_endpoint_auth_method: "none".to_owned(),
    })
}

pub fn redirect_uri_matches(registered: &str, presented: &str) -> bool {
    if registered == presented {
        return true;
    }
    let (Ok(registered), Ok(presented)) = (Url::parse(registered), Url::parse(presented)) else {
        return false;
    };
    is_loopback(&registered)
        && is_loopback(&presented)
        && registered.scheme() == presented.scheme()
        && registered.host_str() == presented.host_str()
        && registered.path() == presented.path()
        && registered.query() == presented.query()
}

pub fn valid_code_verifier(verifier: &str) -> bool {
    (43..=128).contains(&verifier.len())
        && verifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~'))
}

fn valid_redirect_uri(value: &str) -> bool {
    if value.len() > MAX_PARAMETER_LENGTH {
        return false;
    }
    let Ok(uri) = Url::parse(value) else {
        return false;
    };
    uri.fragment().is_none()
        && uri.username().is_empty()
        && uri.password().is_none()
        && (uri.scheme() == "https" || is_loopback(&uri))
}

fn is_loopback(uri: &Url) -> bool {
    uri.scheme() == "http" && matches!(uri.host_str(), Some("localhost" | "127.0.0.1" | "::1"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_mcp_origin_is_the_request_host_with_the_scheme_and_port_of_the_public_url() {
        let cases = [
            (
                "https://insight.example",
                "tenant-b.example",
                Some("https://tenant-b.example"),
            ),
            (
                "https://insight.example",
                "Tenant-B.example.:443",
                Some("https://tenant-b.example"),
            ),
            (
                "http://localhost:8080",
                "localhost",
                Some("http://localhost:8080"),
            ),
            (
                "https://insight.example",
                "",
                Some("https://insight.example"),
            ),
            ("not a url", "tenant-b.example", None),
        ];
        for (public_url, host, expected) in cases {
            assert_eq!(
                super::origin_for_host(public_url, host).as_deref(),
                expected,
                "case: {public_url} on {host:?}"
            );
        }
    }

    use std::error::Error;

    use super::{
        ClientRegistrationRequest, MAX_CLIENT_NAME_CHARS, MAX_PARAMETER_LENGTH,
        redirect_uri_matches, valid_code_verifier, validated_registration,
    };

    type R = Result<(), Box<dyn Error>>;

    fn registration(client_name: &str, redirect_uri: String) -> ClientRegistrationRequest {
        ClientRegistrationRequest {
            client_name: Some(client_name.to_owned()),
            redirect_uris: vec![redirect_uri],
            grant_types: Vec::new(),
            response_types: Vec::new(),
            token_endpoint_auth_method: None,
        }
    }

    fn redirect_uri_of_length(length: usize) -> String {
        let prefix = "https://client.example/";
        format!("{prefix}{}", "a".repeat(length - prefix.len()))
    }

    #[test]
    fn registration_accepts_a_redirect_uri_at_the_parameter_limit() {
        let request = registration("MCP client", redirect_uri_of_length(MAX_PARAMETER_LENGTH));

        assert!(validated_registration(request, "client-id".to_owned()).is_ok());
    }

    #[test]
    fn registration_rejects_a_redirect_uri_over_the_parameter_limit() {
        let request = registration(
            "MCP client",
            redirect_uri_of_length(MAX_PARAMETER_LENGTH + 1),
        );

        assert!(matches!(
            validated_registration(request, "client-id".to_owned()),
            Err("redirect_uris contains an unsupported URI")
        ));
    }

    #[test]
    fn registration_stores_at_most_the_client_name_limit() -> R {
        let long_name = "\u{1F600}".repeat(MAX_CLIENT_NAME_CHARS * 10);
        let request = registration(&long_name, "https://client.example/callback".to_owned());

        let client = validated_registration(request, "client-id".to_owned())
            .map_err(std::io::Error::other)?;

        assert_eq!(client.client_name.chars().count(), MAX_CLIENT_NAME_CHARS);
        Ok(())
    }

    #[test]
    fn registration_applies_supported_public_client_metadata() -> R {
        let request = ClientRegistrationRequest {
            client_name: Some(" Codex ".to_owned()),
            redirect_uris: vec!["http://127.0.0.1:3000/callback".to_owned()],
            grant_types: Vec::new(),
            response_types: Vec::new(),
            token_endpoint_auth_method: None,
        };

        let client = validated_registration(request, "client-id".to_owned())
            .map_err(std::io::Error::other)?;

        assert_eq!(client.client_name, "Codex");
        assert_eq!(client.grant_types, ["authorization_code", "refresh_token"]);
        assert_eq!(client.response_types, ["code"]);
        assert_eq!(client.token_endpoint_auth_method, "none");
        Ok(())
    }

    #[test]
    fn registration_rejects_insecure_non_loopback_redirect() {
        let request = ClientRegistrationRequest {
            client_name: Some("MCP client".to_owned()),
            redirect_uris: vec!["http://client.example/callback".to_owned()],
            grant_types: Vec::new(),
            response_types: Vec::new(),
            token_endpoint_auth_method: None,
        };

        assert!(matches!(
            validated_registration(request, "client-id".to_owned()),
            Err("redirect_uris contains an unsupported URI")
        ));
    }

    #[test]
    fn loopback_redirect_allows_dynamic_port_only() {
        assert!(redirect_uri_matches(
            "http://127.0.0.1:3000/callback?flow=mcp",
            "http://127.0.0.1:49152/callback?flow=mcp"
        ));
        assert!(!redirect_uri_matches(
            "http://127.0.0.1:3000/callback?flow=mcp",
            "http://127.0.0.1:49152/other?flow=mcp"
        ));
    }

    #[test]
    fn pkce_verifier_accepts_only_rfc_unreserved_boundary_values() {
        assert!(valid_code_verifier(&"a".repeat(43)));
        assert!(valid_code_verifier(&"~".repeat(128)));
        assert!(!valid_code_verifier(&"a".repeat(42)));
        assert!(!valid_code_verifier(&"a".repeat(129)));
        assert!(!valid_code_verifier(&format!("{}+", "a".repeat(42))));
    }
}

#[cfg(test)]
mod mcp_resource_tests {
    use super::*;

    const ORIGIN: &str = "https://insight.example.invalid";

    #[test]
    fn every_declared_resource_pairs_with_exactly_one_scope() {
        let mut pairs: Vec<(&str, &str)> = MCP_RESOURCES
            .iter()
            .map(|resource| (resource.path, resource.scope))
            .collect();
        pairs.sort_unstable();

        assert_eq!(pairs, [("/mcp", "mcp:query"), ("/mcp/v3", "mcp:author")]);
    }

    #[test]
    fn the_read_only_resource_does_not_carry_the_authoring_scope() {
        let Some(resource) = mcp_resource_for(ORIGIN, &format!("{ORIGIN}/mcp")) else {
            panic!("the read-only resource is declared");
        };

        assert_eq!(resource.scope, MCP_SCOPE);
        assert_ne!(resource.scope, MCP_AUTHOR_SCOPE);
    }

    #[test]
    fn the_authoring_resource_carries_the_authoring_scope() {
        let Some(resource) = mcp_resource_for(ORIGIN, &format!("{ORIGIN}/mcp/v3")) else {
            panic!("the authoring resource is declared");
        };

        assert_eq!(resource.scope, MCP_AUTHOR_SCOPE);
    }

    #[test]
    fn a_resource_that_is_not_declared_is_not_found() {
        for candidate in [
            format!("{ORIGIN}/mcp/v4"),
            format!("{ORIGIN}/mcp/"),
            ORIGIN.to_owned(),
            "https://elsewhere.example.invalid/mcp".to_owned(),
            format!("{ORIGIN}/mcp?query=1"),
        ] {
            assert!(
                mcp_resource_for(ORIGIN, &candidate).is_none(),
                "should not resolve: {candidate:?}"
            );
        }
    }

    #[test]
    fn a_resource_is_matched_against_this_deployment_s_own_origin() {
        assert!(mcp_resource_for(ORIGIN, "https://other.example.invalid/mcp/v3").is_none());
        assert!(
            mcp_resource_for(
                "https://other.example.invalid",
                "https://other.example.invalid/mcp/v3"
            )
            .is_some()
        );
    }

    #[test]
    fn the_supported_scopes_are_the_declared_ones() {
        let mut scopes = mcp_scopes();
        scopes.sort_unstable();

        assert_eq!(scopes, ["mcp:author", "mcp:query"]);
    }

    #[test]
    fn resource_url_joins_the_origin_and_the_path() {
        let Some(resource) = mcp_resource_for(ORIGIN, &format!("{ORIGIN}/mcp/v3")) else {
            panic!("the authoring resource is declared");
        };

        assert_eq!(
            resource.url(ORIGIN),
            "https://insight.example.invalid/mcp/v3"
        );
    }
}
