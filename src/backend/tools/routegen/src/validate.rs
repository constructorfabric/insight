use std::collections::HashSet;
use std::fmt;

use url::Url;

use crate::schema::{Authentication, MAX_BODY_LIMIT_BYTES, RouteConfig, SUPPORTED_VERSION};

#[derive(Debug)]
pub struct ValidationErrors(pub Vec<String>);

impl fmt::Display for ValidationErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "- {e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ValidationErrors {}

const RESERVED_HEADERS: &[&str] = &[
    "authorization",
    "x-correlation-id",
    "cookie",
    "x-tenant-id",
    "x-source-id",
];
const RESERVED_PREFIX: &str = "x-forwarded-";

pub fn validate(config: &RouteConfig) -> Result<(), ValidationErrors> {
    let mut errors = Vec::new();

    if config.version != SUPPORTED_VERSION {
        errors.push(format!(
            "unsupported schema version {}: this configurator supports version {SUPPORTED_VERSION}",
            config.version
        ));
    }

    for header in &config.defaults.strip_request_headers {
        if !is_valid_header_name(header) {
            errors.push(format!(
                "defaults.strip_request_headers: '{header}' is not a valid HTTP header name"
            ));
        } else if is_reserved_header(header) {
            errors.push(format!(
                "defaults.strip_request_headers: '{header}' is gateway-reserved and stripped \
                 unconditionally -- remove it from this list"
            ));
        }
    }

    let mut seen_prefixes: HashSet<&str> = HashSet::new();
    for route in &config.routes {
        let p = route.prefix.as_str();

        if !seen_prefixes.insert(p) {
            errors.push(format!("duplicate route prefix '{p}'"));
        }

        match route.auth {
            Authentication::Session if !p.starts_with("/api/") => errors.push(format!(
                "session-authenticated route prefix '{p}' must start with '/api/'"
            )),
            Authentication::Bearer if !crate::schema::MCP_PREFIXES.contains(&p) => {
                errors.push(format!(
                    "bearer-authenticated route prefix '{p}' must be one of {}",
                    crate::schema::MCP_PREFIXES.join(", ")
                ));
            }
            Authentication::ApiToken if p != crate::schema::API_TOKEN_PREFIX => {
                errors.push(format!(
                    "api-token route prefix '{p}' must be exactly {}",
                    crate::schema::API_TOKEN_PREFIX
                ));
            }
            Authentication::Session | Authentication::Bearer | Authentication::ApiToken => {}
        }

        if route.api_tokens && !accepts_api_tokens(route.auth, p) {
            errors.push(format!(
                "route '{p}': api_tokens is allowed only on the session routes {} and the \
                 bearer routes {}",
                crate::schema::API_TOKEN_SESSION_PREFIXES.join(", "),
                crate::schema::API_TOKEN_BEARER_PREFIXES.join(", ")
            ));
        }

        match parse_upstream(&route.upstream) {
            Ok(()) => {}
            Err(reason) => errors.push(format!(
                "route '{p}': invalid upstream '{}': {reason}",
                route.upstream
            )),
        }

        if let Some(prefix) = &route.rewrite_prefix {
            if route.strip_prefix == Some(true) {
                errors.push(format!(
                    "route '{p}': set strip_prefix or rewrite_prefix, not both"
                ));
            }
            if !is_path_segment(prefix) {
                errors.push(format!(
                    "route '{p}': rewrite_prefix '{prefix}' must be one path segment of \
                     [A-Za-z0-9_-], such as /v3"
                ));
            }
        }

        for limit in &route.body_limits {
            if !is_exact_path(&limit.path) {
                errors.push(format!(
                    "route '{p}': body_limits path '{}' must start with / and hold only \
                     [A-Za-z0-9_/-]",
                    limit.path
                ));
            }
            if limit.max_bytes == 0 || limit.max_bytes > MAX_BODY_LIMIT_BYTES {
                errors.push(format!(
                    "route '{p}': body_limits max_bytes for '{}' must be 1 to {MAX_BODY_LIMIT_BYTES}",
                    limit.path
                ));
            }
        }

        let resolved = route.resolve(&config.defaults);
        if resolved.timeout_ms == 0 && !resolved.websocket {
            errors.push(format!(
                "route '{p}': timeout_ms 0 is only allowed with websocket: true"
            ));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(ValidationErrors(errors))
    }
}

fn parse_upstream(raw: &str) -> Result<(), String> {
    let url = Url::parse(raw).map_err(|e| e.to_string())?;
    match url.scheme() {
        "http" | "https" => {}
        other => return Err(format!("scheme '{other}' is not http/https")),
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err("missing host".to_owned());
    }
    if url.path() != "/" && !url.path().is_empty() {
        return Err(format!(
            "must not carry a path ('{}'); strip_prefix or rewrite_prefix controls path rewriting",
            url.path()
        ));
    }
    Ok(())
}

fn is_exact_path(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/'))
    })
}

fn is_path_segment(prefix: &str) -> bool {
    prefix.strip_prefix('/').is_some_and(|segment| {
        !segment.is_empty()
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

fn is_reserved_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with(RESERVED_PREFIX) || RESERVED_HEADERS.contains(&lower.as_str())
}

const TCHAR_SYMBOLS: &[u8] = b"!#$%&'*+-.^_`|~";

/// RFC 7230 `token`: one or more `tchar`s (alphanumerics plus [`TCHAR_SYMBOLS`]).
fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || TCHAR_SYMBOLS.contains(&b))
}

fn accepts_api_tokens(auth: Authentication, prefix: &str) -> bool {
    match auth {
        Authentication::Session => crate::schema::API_TOKEN_SESSION_PREFIXES.contains(&prefix),
        Authentication::Bearer => crate::schema::API_TOKEN_BEARER_PREFIXES.contains(&prefix),
        Authentication::ApiToken => false,
    }
}
