//! The mechanism is the pure `access_by_lua` exchange, **not** the stock
//! `auth_request` directive: the two do not compose (an `auth_request` cannot be
//! skipped on a `lua_shared_dict` hit), so the miss-path subrequest is issued
//! from Lua.
use std::fmt::Write as _;

use anyhow::Context as _;
use url::Url;

use crate::schema::{Authentication, ResolvedRoute, RouteConfig, UpstreamPath};

const STUB_STATUS_LISTEN: &str = "127.0.0.1:8090";
const API_TOKEN_AUTHZ_PATH: &str = "/internal/api-token/authz";
const API_TOKEN_CACHE_SIZE: &str = "16m";
const API_TOKEN_MISSES_SIZE: &str = "4m";

#[derive(Debug, Clone)]
pub struct Settings {
    pub listen: u16,
    pub authenticator_url: String,
    pub authz_path: String,
    pub api_token_authz_url: Option<String>,
    pub front_url: String,
    pub mcp_public_url: Option<String>,
    pub jwt_cache_size: String,
    pub authz_connect_timeout_ms: u32,
    pub authz_read_timeout_ms: u32,
    pub worker_connections: u32,
    pub set_real_ip_from: Vec<String>,
    pub hsts: String,
    pub error_log_level: String,
    pub tenant_rate_limit: u32,
    pub tenant_rate_burst: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            listen: 8080,
            authenticator_url: "http://authenticator.insight.svc.cluster.local:8083".to_owned(),
            authz_path: "/internal/authz".to_owned(),
            api_token_authz_url: None,
            front_url: "http://insight-front.insight.svc.cluster.local:8080".to_owned(),
            mcp_public_url: None,
            jwt_cache_size: "64m".to_owned(),
            authz_connect_timeout_ms: 2000,
            authz_read_timeout_ms: 2000,
            worker_connections: 4096,
            set_real_ip_from: Vec::new(),
            hsts: "max-age=31536000; includeSubDomains; preload".to_owned(),
            error_log_level: "info".to_owned(),
            tenant_rate_limit: 0,
            tenant_rate_burst: 0,
        }
    }
}

struct Upstream {
    ident: String,
    scheme: String,
    authority: String,
}

fn authority_of(raw: &str, what: &str) -> anyhow::Result<(String, String)> {
    let url = Url::parse(raw).with_context(|| format!("{what}: invalid URL '{raw}'"))?;
    let host = url
        .host_str()
        .with_context(|| format!("{what}: '{raw}' has no host"))?;
    let port = url
        .port_or_known_default()
        .with_context(|| format!("{what}: '{raw}' has no port"))?;
    Ok((url.scheme().to_owned(), format!("{host}:{port}")))
}

#[derive(Debug, thiserror::Error)]
enum McpPublicUrlError {
    #[error("MCP public URL is invalid: {0}")]
    Parse(#[from] url::ParseError),
    #[error("MCP public URL must be an HTTP(S) origin")]
    InvalidOrigin,
}

fn mcp_resource_metadata_url(
    raw: Option<&str>,
    path: &str,
) -> Result<Option<String>, McpPublicUrlError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let url = Url::parse(raw)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(McpPublicUrlError::InvalidOrigin);
    }

    Ok(Some(format!(
        "{}/.well-known/oauth-protected-resource{path}",
        url.as_str().trim_end_matches('/')
    )))
}

fn upstream_ident(authority: &str) -> String {
    let mut s = String::from("up_");
    for ch in authority.chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch.to_ascii_lowercase());
        } else {
            s.push('_');
        }
    }
    s
}

fn regex_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(
            ch,
            '.' | '^' | '$' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// nginx time literal for a per-route timeout. `0` (websocket-only, validated)
/// becomes a long idle bound -- nginx has no "unlimited" read timeout.
fn timeout_literal(timeout_ms: u64) -> String {
    if timeout_ms == 0 {
        "3600s".to_owned()
    } else if timeout_ms.is_multiple_of(1000) {
        format!("{}s", timeout_ms / 1000)
    } else {
        format!("{timeout_ms}ms")
    }
}

pub fn emit(config: &RouteConfig, settings: &Settings) -> anyhow::Result<String> {
    let routes = config.resolved_routes();

    let mut upstreams: Vec<Upstream> = Vec::new();
    let mut route_upstream: Vec<String> = Vec::with_capacity(routes.len());
    for route in &routes {
        let (scheme, authority) =
            authority_of(&route.upstream, &format!("route '{}'", route.prefix))?;
        let ident = upstream_ident(&authority);
        if !upstreams.iter().any(|u| u.ident == ident) {
            upstreams.push(Upstream {
                ident: ident.clone(),
                scheme,
                authority,
            });
        }
        route_upstream.push(ident);
    }

    let (_, auth_authority) = authority_of(&settings.authenticator_url, "authenticator url")?;
    let (front_scheme, front_authority) = authority_of(&settings.front_url, "front url")?;
    let authz_url = format!(
        "{}{}",
        settings.authenticator_url.trim_end_matches('/'),
        settings.authz_path
    );
    let api_token_authz_url = settings.api_token_authz_url.clone().unwrap_or_else(|| {
        format!(
            "{}{API_TOKEN_AUTHZ_PATH}",
            settings.authenticator_url.trim_end_matches('/')
        )
    });
    let mcp_resource_metadata_url =
        mcp_resource_metadata_url(settings.mcp_public_url.as_deref(), "/mcp")?;

    let mut c = String::new();

    c.push_str(
        "# Generated by routegen from routes.yaml at container startup -- DO NOT EDIT.\n\
         # Source of truth: routes.yaml (shipped as a ConfigMap / compose mount).\n\
         # A route change is a PR to routes.yaml; the container regenerates on restart.\n\
         # See DD-GW-02.\n\n",
    );

    writeln!(c, "worker_processes auto;")?;
    writeln!(c, "error_log /dev/stderr {};", settings.error_log_level)?;
    writeln!(c, "pid /tmp/nginx.pid;")?;
    c.push('\n');
    writeln!(c, "events {{")?;
    writeln!(c, "    worker_connections {};", settings.worker_connections)?;
    writeln!(c, "}}")?;
    c.push('\n');

    writeln!(c, "http {{")?;
    writeln!(c, "    server_tokens off;")?;
    c.push('\n');

    emit_http_runtime(
        &mut c,
        settings,
        &authz_url,
        &api_token_authz_url,
        mcp_resource_metadata_url.as_deref(),
    )?;

    c.push_str("    # --- upstreams (keepalive-pooled) ---\n");
    writeln!(
        c,
        "    upstream authenticator {{ server {auth_authority}; keepalive 32; }}"
    )?;
    for u in &upstreams {
        writeln!(
            c,
            "    upstream {} {{ server {}; keepalive 32; }}",
            u.ident, u.authority
        )?;
    }
    c.push('\n');

    c.push_str(
        "    # coarse per-IP flood guard for /auth/* (G8); precise limiting is in the authenticator\n",
    );
    c.push_str("    limit_req_zone $binary_remote_addr zone=auth_per_ip:10m rate=60r/m;\n\n");

    emit_server(
        &mut c,
        config,
        settings,
        &routes,
        &route_upstream,
        &upstreams,
        (&front_scheme, &front_authority),
    )?;

    emit_stub_status(&mut c)?;

    writeln!(c, "}}")?;

    Ok(c)
}

fn emit_http_runtime(
    c: &mut String,
    settings: &Settings,
    authz_url: &str,
    api_token_authz_url: &str,
    mcp_resource_metadata_url: Option<&str>,
) -> anyhow::Result<()> {
    c.push_str("    # --- OpenResty Lua runtime (DESIGN 3.11; ADR-0001 Option A) ---\n");
    writeln!(c, "    lua_package_path \"/etc/nginx/lua/?.lua;;\";")?;
    writeln!(
        c,
        "    lua_shared_dict jwt_cache {};",
        settings.jwt_cache_size
    )?;
    writeln!(
        c,
        "    lua_shared_dict api_token_cache {API_TOKEN_CACHE_SIZE};"
    )?;
    writeln!(
        c,
        "    lua_shared_dict api_token_misses {API_TOKEN_MISSES_SIZE};"
    )?;
    c.push_str("    lua_shared_dict tenant_requests 1m;\n");
    // local=on reads nameservers from /etc/resolv.conf -- one config for
    // in-cluster (kube-dns) and compose (docker DNS), no per-cluster address.
    c.push_str("    resolver local=on ipv6=off;\n");
    c.push('\n');
    c.push_str("    init_by_lua_block {\n");
    c.push_str("        require(\"gateway\").init({\n");
    writeln!(c, "            authz_url = \"{authz_url}\",")?;
    writeln!(
        c,
        "            api_token_authz_url = \"{api_token_authz_url}\","
    )?;
    match mcp_resource_metadata_url {
        Some(url) => writeln!(c, "            mcp_resource_metadata_url = \"{url}\",")?,
        None => c.push_str("            mcp_resource_metadata_url = nil,\n"),
    }
    writeln!(
        c,
        "            authz_connect_timeout_ms = {},",
        settings.authz_connect_timeout_ms
    )?;
    writeln!(
        c,
        "            authz_read_timeout_ms = {},",
        settings.authz_read_timeout_ms
    )?;
    let rate = settings.tenant_rate_limit;
    let burst = settings.tenant_rate_burst;
    writeln!(c, "            tenant_rate_limit = {rate},")?;
    writeln!(c, "            tenant_rate_burst = {burst},")?;
    c.push_str("        })\n");
    c.push_str("    }\n\n");

    c.push_str("    # --- access log: JSON, never a cookie or a JWT (DESIGN 3.14) ---\n");
    c.push_str("    log_format gateway_json escape=json\n");
    c.push_str("        '{'\n");
    c.push_str("            '\"time\":\"$time_iso8601\",'\n");
    c.push_str("            '\"remote_addr\":\"$remote_addr\",'\n");
    c.push_str("            '\"host\":\"$host\",'\n");
    c.push_str("            '\"method\":\"$request_method\",'\n");
    c.push_str("            '\"uri\":\"$uri\",'\n");
    c.push_str("            '\"status\":$status,'\n");
    c.push_str("            '\"request_time\":$request_time,'\n");
    c.push_str("            '\"upstream_time\":\"$upstream_response_time\",'\n");
    c.push_str("            '\"upstream_addr\":\"$upstream_addr\",'\n");
    c.push_str("            '\"correlation_id\":\"$correlation_id\",'\n");
    c.push_str("            '\"tenant_id\":\"$tenant_id\"'\n");
    c.push_str("        '}';\n");
    c.push_str("    access_log /dev/stdout gateway_json;\n\n");

    if !settings.set_real_ip_from.is_empty() {
        c.push_str("    # --- client-IP truth: trust only the configured ingress hops (G8) ---\n");
        c.push_str("    real_ip_header X-Forwarded-For;\n");
        c.push_str("    real_ip_recursive on;\n");
        for cidr in &settings.set_real_ip_from {
            writeln!(c, "    set_real_ip_from {cidr};")?;
        }
        c.push('\n');
    }

    c.push_str("    proxy_http_version 1.1;\n");
    c.push_str("    # writable temp paths -> non-root + read-only rootfs\n");
    c.push_str("    client_body_temp_path /tmp/client_body;\n");
    c.push_str("    proxy_temp_path /tmp/proxy;\n");
    c.push_str("    fastcgi_temp_path /tmp/fastcgi;\n");
    c.push_str("    uwsgi_temp_path /tmp/uwsgi;\n");
    c.push_str("    scgi_temp_path /tmp/scgi;\n\n");
    Ok(())
}

fn emit_server(
    c: &mut String,
    config: &RouteConfig,
    settings: &Settings,
    routes: &[ResolvedRoute],
    route_upstream: &[String],
    upstreams: &[Upstream],
    (front_scheme, front_authority): (&str, &str),
) -> anyhow::Result<()> {
    writeln!(c, "    server {{")?;
    writeln!(c, "        listen {};", settings.listen)?;
    c.push_str("        server_name _;\n\n");
    c.push_str("        # correlation id is written per request by the Lua exchange\n");
    c.push_str("        set $correlation_id \"-\";\n");
    c.push_str("        # the tenant of a verified gateway JWT; empty on every other request\n");
    c.push_str("        set $tenant_id \"\";\n\n");
    c.push_str("        # the gateway owns security headers regardless of ingress (G9/DD-GW-04)\n");
    writeln!(
        c,
        "        add_header Strict-Transport-Security \"{}\" always;",
        settings.hsts
    )?;
    c.push('\n');

    c.push_str("        # --- health: liveness + LOCAL readiness, never gated on a dependency (3.15) ---\n");
    c.push_str("        location = /healthz {\n");
    c.push_str("            access_log off;\n");
    c.push_str("            default_type text/plain;\n");
    c.push_str("            return 200 \"ok\\n\";\n");
    c.push_str("        }\n\n");

    // SAFETY: XFF is $remote_addr, not $proxy_add_x_forwarded_for -- no Lua runs
    // here, so appending would let a client-supplied hop through as the client.
    c.push_str("        # --- auth API: plain proxy, no exchange (it IS the auth) ---\n");
    c.push_str("        location /auth/ {\n");
    c.push_str("            limit_req zone=auth_per_ip burst=120 nodelay;\n");
    c.push_str("            proxy_pass http://authenticator;\n");
    c.push_str("            proxy_set_header Connection \"\";\n");
    c.push_str("            proxy_set_header Host $host;\n");
    c.push_str("            proxy_set_header X-Forwarded-For $remote_addr;\n");
    c.push_str("            proxy_set_header X-Forwarded-Proto $scheme;\n");
    c.push_str("        }\n\n");

    let mut well_known = vec![
        "/.well-known/oauth-authorization-server".to_owned(),
        "/.well-known/oauth-protected-resource".to_owned(),
        "/.well-known/oauth-protected-resource/mcp".to_owned(),
        "/.well-known/jwks.json".to_owned(),
    ];
    for route in routes {
        if route.auth != Authentication::Bearer {
            continue;
        }
        let path = format!("/.well-known/oauth-protected-resource{}", route.prefix);
        if !well_known.contains(&path) {
            well_known.push(path);
        }
    }

    for path in &well_known {
        writeln!(c, "        location = {path} {{")?;
        c.push_str("            limit_req zone=auth_per_ip burst=120 nodelay;\n");
        c.push_str("            proxy_pass http://authenticator;\n");
        c.push_str("            proxy_set_header Connection \"\";\n");
        c.push_str("            proxy_set_header Host $host;\n");
        c.push_str("            proxy_set_header X-Forwarded-For $remote_addr;\n");
        c.push_str("            proxy_set_header X-Forwarded-Proto $scheme;\n");
        c.push_str("        }\n\n");
    }

    c.push_str("        # --- generated /api routes: full auth + hygiene block per location ---\n");
    for (route, ident) in routes.iter().zip(route_upstream) {
        emit_api_location(c, route, ident, upstreams, config, settings)?;
    }

    c.push_str(
        "        # unmatched /api/* -> 404 (longest-prefix routing means the routes above win)\n",
    );
    c.push_str("        location /api/ {\n");
    c.push_str("            return 404;\n");
    c.push_str("        }\n\n");
    c.push_str("        # /api/authenticator reaches only the authenticator's /v1/ API\n");
    c.push_str("        location ~ ^/api/authenticator(?!/v1/) {\n");
    c.push_str("            return 404;\n");
    c.push_str("        }\n\n");
    c.push_str("        # /internal/* never routes through the gateway (G4 layer 1)\n");
    c.push_str("        location /internal/ {\n");
    c.push_str("            return 404;\n");
    c.push_str("        }\n\n");
    c.push_str(
        "        # the SPA rides through the gateway: one origin, one __Host- cookie (DD-GW-04)\n",
    );
    // Resolve the SPA upstream LAZILY via a variable + the http-block resolver,
    // so the gateway boots even when the frontend is absent (backend-only / API
    // + auth dev against a separately-run SPA). `/` then 502s until a front is
    // up, but `/api/*` and `/auth/*` work. A static `upstream {}` would instead
    // fail nginx config load with "host not found in upstream".
    c.push_str("        location / {\n");
    writeln!(c, "            set $insight_front \"{front_authority}\";")?;
    writeln!(c, "            proxy_pass {front_scheme}://$insight_front;")?;
    c.push_str("            proxy_set_header Connection \"\";\n");
    c.push_str("            proxy_set_header Host $host;\n");
    c.push_str("            proxy_set_header X-Forwarded-For $remote_addr;\n");
    c.push_str("            proxy_set_header X-Forwarded-Proto $scheme;\n");
    c.push_str("        }\n");

    writeln!(c, "    }}")?;

    Ok(())
}

/// SAFETY: a dedicated loopback listener — a main-port allow/deny check could
/// be spoofed, since `remote_addr` there is rewritten from X-Forwarded-For.
fn emit_stub_status(c: &mut String) -> anyhow::Result<()> {
    c.push('\n');
    c.push_str("    # --- nginx counters for the metrics exporter sidecar: loopback-only ---\n");
    writeln!(c, "    server {{")?;
    writeln!(c, "        listen {STUB_STATUS_LISTEN};")?;
    c.push('\n');
    c.push_str("        location = /stub_status {\n");
    c.push_str("            access_log off;\n");
    c.push_str("            stub_status;\n");
    c.push_str("        }\n");
    writeln!(c, "    }}")?;
    Ok(())
}

struct LocationContext<'a> {
    route: &'a ResolvedRoute,
    ident: &'a str,
    scheme: &'a str,
    config: &'a RouteConfig,
    settings: &'a Settings,
}

fn emit_api_location(
    c: &mut String,
    route: &ResolvedRoute,
    ident: &str,
    upstreams: &[Upstream],
    config: &RouteConfig,
    settings: &Settings,
) -> anyhow::Result<()> {
    let scheme = upstreams
        .iter()
        .find(|u| u.ident == *ident)
        .map_or("http", |u| u.scheme.as_str());
    let ctx = LocationContext {
        route,
        ident,
        scheme,
        config,
        settings,
    };

    writeln!(c, "        # route: {} -> {}", route.prefix, route.upstream)?;
    match route.auth {
        Authentication::Session => {
            emit_api_location_block(c, &ctx, "", "", None)?;
        }
        Authentication::ApiToken if route.upstream_path != UpstreamPath::Keep => {
            emit_api_location_block(c, &ctx, "= ", "", None)?;
            emit_api_location_block(c, &ctx, "^~ ", "/", None)?;
        }
        Authentication::Bearer | Authentication::ApiToken => {
            emit_api_location_block(c, &ctx, "= ", "", None)?;
        }
    }
    for limit in &route.body_limits {
        emit_api_location_block(c, &ctx, "= ", &limit.path, Some(limit.max_bytes))?;
    }

    Ok(())
}

fn bearer_metadata(settings: &Settings, route: &ResolvedRoute) -> anyhow::Result<String> {
    let url = mcp_resource_metadata_url(settings.mcp_public_url.as_deref(), &route.prefix)
        .map_err(|error| anyhow::anyhow!("route '{}': {error}", route.prefix))?;
    Ok(url.map_or_else(|| "nil".to_owned(), |url| format!("\"{url}\"")))
}

fn emit_api_location_block(
    c: &mut String,
    ctx: &LocationContext<'_>,
    modifier: &str,
    suffix: &str,
    max_body_bytes: Option<u64>,
) -> anyhow::Result<()> {
    let LocationContext {
        route,
        ident,
        scheme,
        config,
        settings,
    } = ctx;
    writeln!(c, "        location {modifier}{}{suffix} {{", route.prefix)?;
    if let Some(bytes) = max_body_bytes {
        writeln!(c, "            client_max_body_size {bytes};")?;
    }
    match route.auth {
        Authentication::Session if route.api_tokens => {
            c.push_str(
                "            access_by_lua_block { require(\"gateway\").session_or_api_token() }\n",
            );
        }
        Authentication::Session => {
            c.push_str("            access_by_lua_block { require(\"gateway\").exchange() }\n");
        }
        Authentication::Bearer if route.api_tokens => {
            let metadata = bearer_metadata(settings, route)?;
            writeln!(
                c,
                "            access_by_lua_block {{ require(\"gateway\").bearer_or_api_token({metadata}, \"{}\", \"{}\") }}",
                route.mcp_scope, route.prefix
            )?;
        }
        Authentication::Bearer => {
            let metadata = bearer_metadata(settings, route)?;
            writeln!(
                c,
                "            access_by_lua_block {{ require(\"gateway\").pass_bearer({metadata}, \"{}\") }}",
                route.mcp_scope
            )?;
        }
        Authentication::ApiToken => {
            c.push_str("            access_by_lua_block { require(\"gateway\").api_token() }\n");
        }
    }
    match &route.upstream_path {
        UpstreamPath::Keep => {}
        UpstreamPath::Strip => {
            writeln!(
                c,
                "            rewrite ^{}/?(.*)$ /$1 break;",
                regex_escape(&route.prefix)
            )?;
        }
        UpstreamPath::Replace(prefix) => {
            writeln!(
                c,
                "            rewrite ^{}(/.*)?$ {prefix}$1 break;",
                regex_escape(&route.prefix)
            )?;
        }
    }
    writeln!(c, "            proxy_pass {scheme}://{ident};")?;
    match route.auth {
        Authentication::Session | Authentication::ApiToken => {
            c.push_str("            proxy_set_header Host $host;\n");
        }
        Authentication::Bearer => {
            c.push_str("            proxy_set_header Host localhost;\n");
            // SAFETY: the MCP token audience is per Host; the service compares it with this value.
            c.push_str("            proxy_set_header X-Forwarded-Host $host;\n");
        }
    }
    if route.websocket {
        c.push_str("            proxy_set_header Upgrade $http_upgrade;\n");
        c.push_str("            proxy_set_header Connection \"upgrade\";\n");
    } else {
        c.push_str("            proxy_set_header Connection \"\";\n");
    }
    c.push_str("            proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n");
    c.push_str("            proxy_set_header X-Forwarded-Proto $scheme;\n");
    // SAFETY: a client must never name the tenant or the source; only a verified token does.
    c.push_str("            proxy_set_header X-Tenant-Id \"\";\n");
    c.push_str("            proxy_set_header X-Source-Id \"\";\n");
    for header in &config.defaults.strip_request_headers {
        writeln!(c, "            proxy_set_header {header} \"\";")?;
    }
    c.push_str("            proxy_connect_timeout 5s;\n");
    let t = timeout_literal(route.timeout_ms);
    writeln!(c, "            proxy_read_timeout {t};")?;
    writeln!(c, "            proxy_send_timeout {t};")?;
    c.push_str("            proxy_buffering off;\n");
    c.push_str("        }\n\n");
    Ok(())
}
