#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use routegen::{Settings, generate};

fn fixture(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("read fixture {}: {e}", p.display()))
}

fn assert_golden(routes: &str, conf: &str) {
    let got = generate(&fixture(routes), &Settings::default()).expect("generate should succeed");
    let expected = fixture(conf);
    assert_eq!(
        got, expected,
        "{conf} drifted from {routes}; regenerate it with routegen and commit the result"
    );
}

#[test]
fn golden_full() {
    assert_golden("full.routes.yaml", "full.nginx.conf");
}

#[test]
fn golden_strip_prefix() {
    assert_golden("stripprefix.routes.yaml", "stripprefix.nginx.conf");
}

#[test]
fn api_token_route_can_strip_its_platform_prefix() {
    let routes = "version: 1\nroutes:\n  - prefix: /api/sql/query\n    upstream: http://analytics:8086\n    auth: api_token\n    strip_prefix: true\n";

    let conf = generate(routes, &Settings::default())
        .unwrap_or_else(|error| panic!("api-token route should generate: {error}"));

    assert!(conf.contains("location = /api/sql/query {"));
    assert!(conf.contains("location ^~ /api/sql/query/ {"));
    assert!(!conf.contains("location /api/sql/query {"));
    assert_eq!(conf.matches("require(\"gateway\").api_token()").count(), 2);
    assert_eq!(
        conf.matches("rewrite ^/api/sql/query/?(.*)$ /$1 break;")
            .count(),
        2
    );
    assert!(!conf.contains("require(\"gateway\").exchange()"));
    assert!(!conf.contains("require(\"gateway\").pass_bearer()"));
}

#[test]
fn api_token_route_bypasses_session_and_mcp_oauth() {
    let routes = "version: 1\nroutes:\n  - prefix: /api/sql/query\n    upstream: http://analytics:8086\n    auth: api_token\n";
    let conf = generate(routes, &Settings::default()).unwrap();
    assert!(conf.contains("location = /api/sql/query {"));
    assert!(conf.contains("require(\"gateway\").api_token()"));
    assert!(!conf.contains("require(\"gateway\").pass_bearer()"));
    assert!(!conf.contains("require(\"gateway\").exchange()"));
    let sql_location = conf
        .split("location = /api/sql/query {")
        .nth(1)
        .unwrap()
        .split("        }\n")
        .next()
        .unwrap();
    for directive in [
        "proxy_set_header Host $host;",
        "proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;",
        "proxy_set_header X-Forwarded-Proto $scheme;",
        "proxy_connect_timeout 5s;",
        "proxy_read_timeout 30s;",
        "proxy_buffering off;",
    ] {
        assert!(sql_location.contains(directive), "missing: {directive}");
    }
    assert!(
        generate(
            &routes.replace("/api/sql/query", "/mcp"),
            &Settings::default()
        )
        .is_err()
    );
}

#[test]
fn api_token_exchange_url_can_point_elsewhere() {
    let routes = "version: 1\nroutes:\n  - prefix: /api/sql/query\n    upstream: http://analytics:8086\n    auth: api_token\n";
    let conf = generate(
        routes,
        &Settings {
            api_token_authz_url: Some("http://api-token-stub:9091/exchange".to_owned()),
            ..Settings::default()
        },
    )
    .unwrap();
    assert!(conf.contains("api_token_authz_url = \"http://api-token-stub:9091/exchange\","));
}

#[test]
fn tenant_rate_limit_reaches_the_lua_runtime_with_its_dict() {
    let routes =
        "version: 1\nroutes:\n  - prefix: /api/analytics\n    upstream: http://analytics:8081\n";
    let cases = [
        (Settings::default(), 0, 0),
        (
            Settings {
                tenant_rate_limit: 7,
                tenant_rate_burst: 3,
                ..Settings::default()
            },
            7,
            3,
        ),
    ];
    for (settings, rate, burst) in cases {
        let conf = generate(routes, &settings).unwrap();
        assert_eq!(
            conf.matches("lua_shared_dict tenant_requests 1m;").count(),
            1,
            "rate {rate}: the limiter needs its shared dict"
        );
        assert!(
            conf.contains(&format!("tenant_rate_limit = {rate},")),
            "rate {rate} must reach gateway.init"
        );
        assert!(
            conf.contains(&format!("tenant_rate_burst = {burst},")),
            "burst {burst} must reach gateway.init"
        );
    }
}

#[test]
fn api_token_is_refused_on_any_other_prefix() {
    for prefix in ["/api/v3", "/api/sql/query/x", "/api/sql", "/mcp"] {
        let routes = format!(
            "version: 1\nroutes:\n  - prefix: {prefix}\n    upstream: http://core:8086\n    auth: api_token\n"
        );
        let err = generate(&routes, &Settings::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("/api/sql/query"), "{prefix}: {err}");
    }
}

#[test]
fn a_v3_route_with_api_tokens_also_takes_a_personal_token() {
    let routes = "version: 1\nroutes:\n  - prefix: /api/v3\n    upstream: http://core:8086\n    strip_prefix: true\n    api_tokens: true\n  - prefix: /mcp/v3\n    upstream: http://core:8087\n    auth: bearer\n    mcp_scope: mcp:author\n    api_tokens: true\n";
    let conf = generate(routes, &Settings::default()).unwrap();

    assert!(conf.contains("access_by_lua_block { require(\"gateway\").session_or_api_token() }"));
    assert!(!conf.contains("require(\"gateway\").exchange()"));
    assert!(conf.contains(
        "access_by_lua_block { require(\"gateway\").bearer_or_api_token(nil, \"mcp:author\", \"/mcp/v3\") }"
    ));
}

#[test]
fn a_rewrite_prefix_replaces_the_route_prefix_upstream() {
    let routes = "version: 1\nroutes:\n  - prefix: /api/v3\n    upstream: http://analytics:8081\n    rewrite_prefix: /v3\n    api_tokens: true\n";
    let conf = generate(routes, &Settings::default()).unwrap();

    assert!(conf.contains("rewrite ^/api/v3(/.*)?$ /v3$1 break;"));
    assert!(!conf.contains("rewrite ^/api/v3/?(.*)$ /$1 break;"));
}

#[test]
fn a_rewrite_prefix_must_be_one_safe_path_segment_and_excludes_strip_prefix() {
    let cases = [
        ("/v3", "    strip_prefix: true\n", "not both"),
        ("v3", "", "one path segment"),
        ("/", "", "one path segment"),
        ("/v3/x", "", "one path segment"),
        ("/v3$1", "", "one path segment"),
        ("/v3 break", "", "one path segment"),
    ];
    for (prefix, extra, expected) in cases {
        let routes = format!(
            "version: 1\nroutes:\n  - prefix: /api/v3\n    upstream: http://analytics:8081\n    rewrite_prefix: \"{prefix}\"\n{extra}"
        );
        let err = generate(&routes, &Settings::default())
            .expect_err(&format!(
                "should reject rewrite_prefix {prefix:?} with {extra:?}"
            ))
            .to_string();
        assert!(err.contains(expected), "{prefix:?}: {err}");
    }
}

#[test]
fn api_tokens_are_refused_on_routes_outside_the_allowlist() {
    let cases = [
        ("/api/analytics", "session"),
        ("/api/sql/query", "api_token"),
        ("/mcp", "bearer"),
        ("/mcp/v3", "session"),
    ];
    for (prefix, auth) in cases {
        let routes = format!(
            "version: 1\nroutes:\n  - prefix: {prefix}\n    upstream: http://core:8086\n    auth: {auth}\n    api_tokens: true\n"
        );
        let result = generate(&routes, &Settings::default());
        let err = result.expect_err(&format!("should reject api_tokens on {prefix} ({auth})"));
        assert!(
            err.to_string().contains("api_tokens"),
            "{prefix} ({auth}): {err}"
        );
    }
}

#[test]
fn every_session_location_has_the_hygiene_block() {
    let conf = generate(&fixture("full.routes.yaml"), &Settings::default()).unwrap();
    assert_eq!(
        conf.matches("access_by_lua_block { require(\"gateway\").exchange() }")
            .count(),
        4
    );
    assert!(conf.contains("location /api/ {\n            return 404;"));
    assert!(conf.contains("location /internal/ {\n            return 404;"));
    assert!(conf.contains("location /auth/ {"));
    assert!(conf.contains("location / {\n            set $insight_front \""));
    assert!(conf.contains("proxy_pass http://$insight_front;"));
    assert!(conf.contains("add_header Strict-Transport-Security"));
}

#[test]
fn real_ip_emitted_only_when_trusted_cidrs_configured() {
    let yaml = fixture("full.routes.yaml");
    let default = generate(&yaml, &Settings::default()).unwrap();
    assert!(!default.contains("set_real_ip_from"));
    assert!(!default.contains("real_ip_header"));
    let with_trust = generate(
        &yaml,
        &Settings {
            set_real_ip_from: vec!["10.0.0.0/8".into(), "192.168.0.0/16".into()],
            ..Settings::default()
        },
    )
    .unwrap();
    assert!(with_trust.contains("real_ip_header X-Forwarded-For;"));
    assert!(with_trust.contains("set_real_ip_from 10.0.0.0/8;"));
    assert!(with_trust.contains("set_real_ip_from 192.168.0.0/16;"));
}

#[test]
fn generate_rejects_set_real_ip_from_that_is_not_an_ip_or_cidr() {
    let yaml = fixture("full.routes.yaml");
    let err = generate(
        &yaml,
        &Settings {
            set_real_ip_from: vec!["*".into()],
            ..Settings::default()
        },
    )
    .expect_err("star is not a trusted CIDR");
    assert!(
        err.to_string().contains("expected an IP address or CIDR"),
        "{err}"
    );
}

#[test]
fn locations_without_lua_hygiene_never_append_to_a_client_supplied_xff() {
    let conf = generate(&fixture("full.routes.yaml"), &Settings::default()).unwrap();
    for block in conf.split("        location ").skip(1) {
        let head = block.lines().next().unwrap_or_default();
        if block.contains("access_by_lua_block") || !block.contains("X-Forwarded-For") {
            continue;
        }
        assert!(
            block.contains("proxy_set_header X-Forwarded-For $remote_addr;"),
            "location without Lua hygiene must author XFF from $remote_addr: {head}"
        );
        assert!(
            !block.contains("$proxy_add_x_forwarded_for"),
            "location without Lua hygiene must not append to a client XFF: {head}"
        );
    }
}

#[test]
fn stub_status_is_loopback_only() {
    let conf = generate(&fixture("full.routes.yaml"), &Settings::default()).unwrap();
    let status_server = conf
        .split("server {")
        .find(|s| s.contains("stub_status;"))
        .expect("a server block serving stub_status");
    let listens: Vec<&str> = status_server
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("listen "))
        .collect();
    assert_eq!(listens, ["listen 127.0.0.1:8090;"]);
}

#[test]
fn mcp_oauth_metadata_and_jwks_are_fronted_by_the_gateway() {
    let conf = generate(&fixture("full.routes.yaml"), &Settings::default()).unwrap();
    assert!(conf.contains("location = /.well-known/oauth-authorization-server"));
    assert!(conf.contains("location = /.well-known/oauth-protected-resource/mcp"));
    assert!(conf.contains("location = /.well-known/jwks.json"));
    assert!(!conf.contains("location = /.well-known/openid-configuration"));
}

#[test]
fn configured_mcp_origin_reaches_bearer_challenges() {
    let conf = generate(
        &fixture("full.routes.yaml"),
        &Settings {
            mcp_public_url: Some("https://insight.example.com".to_owned()),
            ..Settings::default()
        },
    )
    .unwrap();
    assert!(conf.contains(
        "mcp_resource_metadata_url = \"https://insight.example.com/.well-known/oauth-protected-resource/mcp\""
    ));
}

#[test]
fn rejects_mcp_public_url_with_a_path() {
    let result = generate(
        &fixture("full.routes.yaml"),
        &Settings {
            mcp_public_url: Some("https://insight.example.com/base".to_owned()),
            ..Settings::default()
        },
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("MCP public URL must be an HTTP(S) origin")
    );
}

#[test]
fn rejects_a_front_url_with_no_host() {
    for front_url in ["insight-front:8080", "unix:/run/insight-front.sock"] {
        let result = generate(
            &fixture("full.routes.yaml"),
            &Settings {
                front_url: front_url.to_owned(),
                ..Settings::default()
            },
        );
        let error = format!(
            "{:#}",
            result.expect_err("a host-less front url must be rejected")
        );
        assert!(
            error.contains("front url") && error.contains("has no host"),
            "should name the front url: {front_url:?} gave {error}"
        );
    }
}

fn reject(yaml: &str) -> String {
    let err = generate(yaml, &Settings::default())
        .expect_err("expected validation to reject this config");
    format!("{err:#}")
}

#[test]
fn rejects_unknown_version() {
    let e = reject("version: 99\nroutes: []\n");
    assert!(e.contains("unsupported schema version 99"), "{e}");
}

#[test]
fn rejects_duplicate_prefix() {
    let e = reject(
        "version: 1\nroutes:\n\
         - {prefix: /api/a, upstream: 'http://h:1'}\n\
         - {prefix: /api/a, upstream: 'http://h:2'}\n",
    );
    assert!(e.contains("duplicate route prefix '/api/a'"), "{e}");
}

#[test]
fn rejects_prefix_outside_api() {
    let e = reject("version: 1\nroutes:\n- {prefix: /admin, upstream: 'http://h:1'}\n");
    assert!(e.contains("must start with '/api/'"), "{e}");
}

#[test]
fn rejects_upstream_without_host() {
    let e = reject("version: 1\nroutes:\n- {prefix: /api/a, upstream: 'http://:8080'}\n");
    assert!(e.contains("invalid upstream"), "{e}");
}

#[test]
fn rejects_upstream_with_bad_scheme() {
    let e = reject("version: 1\nroutes:\n- {prefix: /api/a, upstream: 'ftp://h:21'}\n");
    assert!(e.contains("scheme 'ftp' is not http/https"), "{e}");
}

#[test]
fn rejects_upstream_with_path() {
    let e = reject("version: 1\nroutes:\n- {prefix: /api/a, upstream: 'http://h:1/base'}\n");
    assert!(e.contains("must not carry a path"), "{e}");
}

#[test]
fn rejects_zero_timeout_without_websocket() {
    let e =
        reject("version: 1\nroutes:\n- {prefix: /api/a, upstream: 'http://h:1', timeout_ms: 0}\n");
    assert!(
        e.contains("timeout_ms 0 is only allowed with websocket: true"),
        "{e}"
    );
}

#[test]
fn allows_zero_timeout_with_websocket() {
    let ok = generate(
        "version: 1\nroutes:\n\
         - {prefix: /api/ws, upstream: 'http://h:1', timeout_ms: 0, websocket: true}\n",
        &Settings::default(),
    );
    assert!(ok.is_ok(), "{ok:?}");
}

#[test]
fn rejects_reserved_strip_headers() {
    for header in [
        "Authorization",
        "X-Correlation-Id",
        "X-Forwarded-For",
        "Cookie",
        "X-Tenant-ID",
        "X-Source-Id",
    ] {
        let e = reject(&format!(
            "version: 1\ndefaults:\n  strip_request_headers: [{header}]\nroutes: []\n"
        ));
        assert!(e.contains("gateway-reserved"), "{header}: {e}");
    }
}

#[test]
fn every_api_location_strips_the_tenant_and_source_headers() {
    let conf = generate(&fixture("full.routes.yaml"), &Settings::default())
        .expect("generate should succeed");
    let api_locations = conf.matches("access_by_lua_block").count();
    assert!(api_locations > 0, "the fixture must have /api locations");
    for header in ["X-Tenant-Id", "X-Source-Id"] {
        assert_eq!(
            conf.matches(&format!("proxy_set_header {header} \"\";"))
                .count(),
            api_locations,
            "every /api location must clear {header}"
        );
    }
}

#[test]
fn rejects_invalid_header_name() {
    let e =
        reject("version: 1\ndefaults:\n  strip_request_headers: [\"bad header\"]\nroutes: []\n");
    assert!(e.contains("not a valid HTTP header name"), "{e}");
}

#[test]
fn rejects_unknown_yaml_field() {
    let e = reject("version: 1\nbogus: true\nroutes: []\n");
    assert!(e.contains("parse routes.yaml"), "{e}");
}

#[test]
fn reports_all_violations_at_once() {
    let e = reject(
        "version: 1\nroutes:\n\
         - {prefix: /nope, upstream: 'http://h:1'}\n\
         - {prefix: /api/b, upstream: 'not-a-url'}\n",
    );
    assert!(e.contains("must start with '/api/'"), "{e}");
    assert!(e.contains("invalid upstream"), "{e}");
}

#[test]
fn a_body_limit_raises_the_cap_on_its_exact_path_only() {
    let routes = "version: 1\nroutes:\n  - prefix: /api/v3\n    upstream: http://analytics:8081\n    rewrite_prefix: /v3\n    api_tokens: true\n    body_limits:\n      - path: /v1/raw-data/batch\n        max_bytes: 8388608\n";
    let conf = generate(routes, &Settings::default()).unwrap();

    let exact = conf
        .split("        location = /api/v3/v1/raw-data/batch {\n")
        .nth(1)
        .and_then(|rest| rest.split("        }\n").next())
        .unwrap_or_else(|| panic!("an exact location for the batch path: {conf}"));
    assert!(exact.contains("client_max_body_size 8388608;"), "{exact}");
    assert!(exact.contains("session_or_api_token()"), "{exact}");
    assert!(
        exact.contains("rewrite ^/api/v3(/.*)?$ /v3$1 break;"),
        "{exact}"
    );
    assert_eq!(
        conf.matches("client_max_body_size").count(),
        1,
        "no other location raises the cap: {conf}"
    );
}

#[test]
fn a_body_limit_names_a_plain_path_and_a_bounded_size() {
    let cases = [
        ("v1/raw-data/batch", 8, "must start with /"),
        ("/", 8, "must start with /"),
        ("/v1/raw data", 8, "must start with /"),
        ("/v1/(.*)", 8, "must start with /"),
        ("/v1/raw-data/batch", 0, "max_bytes"),
        ("/v1/raw-data/batch", 64 * 1024 * 1024 + 1, "max_bytes"),
    ];
    for (path, bytes, expected) in cases {
        let routes = format!(
            "version: 1\nroutes:\n  - prefix: /api/v3\n    upstream: http://core:8086\n    strip_prefix: true\n    body_limits:\n      - path: \"{path}\"\n        max_bytes: {bytes}\n"
        );
        let err = generate(&routes, &Settings::default())
            .expect_err(&format!("should reject {path:?} with {bytes}"))
            .to_string();
        assert!(err.contains(expected), "{path:?} {bytes}: {err}");
    }
}
