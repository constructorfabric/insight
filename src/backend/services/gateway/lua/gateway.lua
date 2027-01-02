-- The auth_request directive is deliberately NOT used: it cannot be skipped on a
-- lua_shared_dict hit, so the miss-path subrequest is issued from Lua, which is
-- why the http block carries a `resolver` (cosockets do their own DNS).

local http = require("resty.http")
local uuid = require("resty.uuid")
local errors = require("errors")
local limit_req = require("resty.limit.req")
local resty_sha256 = require("resty.sha256")
local resty_string = require("resty.string")

local _M = {}

local CACHE = "jwt_cache"
local API_TOKEN_CACHE = "api_token_cache"
local API_TOKEN_MISSES = "api_token_misses"
local API_TOKEN_PREFIX = "iapi_"
local API_TOKEN_MISS_RATE = 10
local API_TOKEN_MISS_BURST = 20
local TENANT_REQUESTS = "tenant_requests"

local cfg = {
    authz_url = nil,
    api_token_authz_url = nil,
    mcp_resource_metadata_url = nil,
    authz_connect_timeout_ms = 2000,
    authz_read_timeout_ms = 2000,
    tenant_rate_limit = 0,
    tenant_rate_burst = 0,
}

function _M.init(opts)
    cfg.authz_url = opts.authz_url
    cfg.api_token_authz_url = opts.api_token_authz_url
    cfg.mcp_resource_metadata_url = opts.mcp_resource_metadata_url
    cfg.authz_connect_timeout_ms = opts.authz_connect_timeout_ms or cfg.authz_connect_timeout_ms
    cfg.authz_read_timeout_ms = opts.authz_read_timeout_ms or cfg.authz_read_timeout_ms
    cfg.tenant_rate_limit = opts.tenant_rate_limit or cfg.tenant_rate_limit
    cfg.tenant_rate_burst = opts.tenant_rate_burst or cfg.tenant_rate_burst
end

-- Extract the __Host-sid value from the Cookie header. The stock $cookie_*
-- variables cannot address the dash in the name, hence the manual match.
local function read_sid(cookie)
    if not cookie then
        return nil
    end
    return string.match(cookie, "__Host%-sid=([^;]+)")
end

local function strip_cookie(cookie)
    if not cookie then
        return nil
    end
    local kept = {}
    for pair in string.gmatch(cookie, "[^;]+") do
        local trimmed = string.gsub(pair, "^%s*(.-)%s*$", "%1")
        if trimmed ~= "" and not string.find(trimmed, "^__Host%-sid=") then
            kept[#kept + 1] = trimmed
        end
    end
    if #kept == 0 then
        return nil
    end
    return table.concat(kept, "; ")
end

local UUID_PATTERN = "^%x%x%x%x%x%x%x%x%-%x%x%x%x%-%x%x%x%x%-%x%x%x%x%-%x%x%x%x%x%x%x%x%x%x%x%x$"

-- SAFETY: the tenant is the key of the access log and the tenant rate limit; it never authorizes anything.
local function gateway_tenant(res)
    local tenant = res.headers["X-Gateway-Tenant"]
    if type(tenant) ~= "string" or not string.match(tenant, UUID_PATTERN) then
        ngx.log(ngx.WARN, "Authenticator exchange returned no valid X-Gateway-Tenant. The request has no tenant rate limit.")
        return ""
    end
    return tenant
end

-- INVARIANT: one shm value holds the JWT and its tenant, so LRU eviction can never split them.
local function pack_grant(jwt, tenant)
    return tenant .. "\n" .. jwt
end

local function unpack_grant(value)
    if type(value) ~= "string" then
        return nil
    end
    local tenant, jwt = string.match(value, "^([^\n]*)\n(.+)$")
    return jwt, tenant
end

local function parse_max_age(cache_control)
    if not cache_control or string.find(cache_control, "no%-store") then
        return nil
    end
    local v = string.match(cache_control, "max%-age=(%d+)")
    return v and tonumber(v) or nil
end

-- SAFETY: a grant serves only the Host it was exchanged on; the authenticator checks that Host.
local function resolve_bearer(cookie, sid)
    local host = ngx.var.host
    local key = host .. ":" .. sid
    local cache = ngx.shared[CACHE]
    local jwt, tenant = unpack_grant(cache:get(key))
    if jwt then
        return jwt, nil, tenant
    end

    local httpc = http.new()
    httpc:set_timeouts(
        cfg.authz_connect_timeout_ms,
        cfg.authz_read_timeout_ms,
        cfg.authz_read_timeout_ms
    )
    local res, err = httpc:request_uri(cfg.authz_url, {
        method = "GET",
        headers = { ["Cookie"] = cookie, ["X-Gateway-Host"] = host },
    })
    if not res then
        return nil, function() return errors.unavailable(err) end
    end
    if res.status == 401 then
        return nil, errors.unauthorized
    end
    if res.status ~= 200 then
        return nil, function() return errors.unavailable("authz status " .. tostring(res.status)) end
    end
    local bearer = res.headers["X-Gateway-Jwt"]
    if not bearer or bearer == "" then
        return nil, function() return errors.unavailable("authz 200 without X-Gateway-Jwt") end
    end
    local tenant = gateway_tenant(res)

    -- Fixed-size shm with native LRU: set(), never safe_set() (DESIGN 3.11).
    local ttl = parse_max_age(res.headers["Cache-Control"])
    if ttl and ttl > 0 then
        cache:set(key, pack_grant(bearer, tenant), ttl)
    end
    return bearer, nil, tenant
end

local tenant_limiter

-- SAFETY: call only with a tenant from the authenticator exchange; a pass_bearer token is not verified here.
local function limit_tenant(tenant)
    if tenant == nil or tenant == "" or cfg.tenant_rate_limit <= 0 then
        return
    end
    if not tenant_limiter then
        tenant_limiter = assert(limit_req.new(TENANT_REQUESTS, cfg.tenant_rate_limit, cfg.tenant_rate_burst))
    end

    local delay, err = tenant_limiter:incoming(tenant, true)
    if delay then
        return
    end
    if err == "rejected" then
        return errors.tenant_rate_limited()
    end
    ngx.log(ngx.ERR, "Tenant rate limiter failed. The request passes without a limit: ", err)
end

local function set_request_context()
    local corr = uuid.generate_time_v7()
    ngx.req.set_header("X-Correlation-Id", corr)
    ngx.var.correlation_id = corr

    ngx.req.clear_header("X-Forwarded-For")
    ngx.req.clear_header("X-Forwarded-Proto")
    ngx.req.clear_header("X-Forwarded-Host")
end

function _M.exchange()
    local cookie = ngx.var.http_cookie
    local sid = read_sid(cookie)
    if not sid then
        return errors.unauthorized()
    end

    local bearer, deny, tenant = resolve_bearer(cookie, sid)
    if not bearer then
        return deny()
    end

    ngx.req.set_header("Authorization", bearer)
    ngx.var.tenant_id = tenant

    local remaining = strip_cookie(cookie)
    if remaining then
        ngx.req.set_header("Cookie", remaining)
    else
        ngx.req.clear_header("Cookie")
    end

    set_request_context()
    return limit_tenant(tenant)
end

-- The MCP resource of each tenant is on its own Host, so the challenge names that Host.
local function resource_metadata_on_host(resource_metadata_url)
    local metadata = resource_metadata_url
    if metadata == nil or metadata == "" then
        metadata = cfg.mcp_resource_metadata_url
    end
    if metadata == nil then
        return nil
    end
    local host = ngx.var.host
    return (string.gsub(metadata, "^(https?://)[^/:]+", function(scheme)
        return scheme .. host
    end, 1))
end

function _M.pass_bearer(resource_metadata_url, scope)
    local authorization = ngx.var.http_authorization
    local scheme, token = string.match(authorization or "", "^(%S+) (%S+)$")
    if not scheme or string.lower(scheme) ~= "bearer" or not token then
        return errors.bearer_unauthorized(resource_metadata_on_host(resource_metadata_url), scope)
    end

    ngx.req.clear_header("Cookie")
    set_request_context()
end

local miss_limiter

local function api_token_miss_limiter()
    if not miss_limiter then
        miss_limiter = assert(limit_req.new(API_TOKEN_MISSES, API_TOKEN_MISS_RATE, API_TOKEN_MISS_BURST))
    end
    return miss_limiter
end

local function sha256_hex(value)
    local digest = resty_sha256:new()
    digest:update(value)
    return resty_string.to_hex(digest:final())
end

local function api_token_unavailable(reason)
    ngx.log(ngx.ERR, "API token exchange failed: ", reason)
    return "unavailable"
end

local function exchange_api_token(token, scope, resource)
    local key_id = string.match(token, "^iapi_v1_(%x+)%.")
    if not key_id then
        return nil, "unauthenticated"
    end
    local cache = ngx.shared[API_TOKEN_CACHE]
    local host = ngx.var.host
    local key = "api_token:" .. host .. ":" .. scope .. ":" .. (resource or "") .. ":" .. key_id .. ":"
        .. sha256_hex(token)
    local cached_jwt, cached_tenant = unpack_grant(cache:get(key))
    if cached_jwt then
        return cached_jwt, nil, cached_tenant
    end

    local delay, limit_err = api_token_miss_limiter():incoming(ngx.var.remote_addr, true)
    if not delay then
        if limit_err == "rejected" then
            return nil, "rate_limited"
        end
        return nil, api_token_unavailable("limiter: " .. tostring(limit_err))
    end

    local httpc = http.new()
    httpc:set_timeouts(
        cfg.authz_connect_timeout_ms,
        cfg.authz_read_timeout_ms,
        cfg.authz_read_timeout_ms
    )
    local res, err = httpc:request_uri(cfg.api_token_authz_url, {
        method = "GET",
        query = { scope = scope, resource = resource },
        headers = { ["Authorization"] = "Bearer " .. token, ["X-Gateway-Host"] = host },
    })
    if not res then
        return nil, api_token_unavailable(err)
    end
    if res.status == 401 then
        return nil, "unauthenticated"
    end
    if res.status == 403 then
        return nil, "missing_scope"
    end
    if res.status ~= 200 then
        return nil, api_token_unavailable("authz status " .. tostring(res.status))
    end
    local jwt = res.headers["X-Gateway-Jwt"]
    if not jwt or jwt == "" then
        return nil, api_token_unavailable("authz 200 without X-Gateway-Jwt")
    end
    local tenant = gateway_tenant(res)

    local ttl = parse_max_age(res.headers["Cache-Control"])
    if ttl and ttl > 0 then
        cache:set(key, pack_grant(jwt, tenant), ttl)
    end
    return jwt, nil, tenant
end

local SQL_API_SCOPE = "sql:read"
local V3_API_SCOPE = "v3:api"
local V3_DATA_WRITE_SCOPE = "v3:data-write"
local V3_MCP_SCOPE = "v3:mcp"
local READ_METHODS = { GET = true, HEAD = true, OPTIONS = true }
-- INVARIANT: every path prefix a v3 request can carry in the access phase, after the route rewrite.
local V3_PATH_PREFIXES = { "/api/v3", "/v3" }
-- INVARIANT: these are every v3 path that writes data records or dataset declarations.
local V3_DATA_WRITE_PREFIXES = { "/v1/raw-data", "/v1/datasets" }

local function under(path, prefix)
    return path == prefix or string.sub(path, 1, #prefix + 1) == prefix .. "/"
end

local function v3_api_scope(method, path)
    if READ_METHODS[method] then
        return V3_API_SCOPE
    end
    for _, prefix in ipairs(V3_PATH_PREFIXES) do
        if under(path, prefix) then
            path = string.sub(path, #prefix + 1)
            break
        end
    end
    for _, prefix in ipairs(V3_DATA_WRITE_PREFIXES) do
        if under(path, prefix) then
            return V3_DATA_WRITE_SCOPE
        end
    end
    return V3_API_SCOPE
end

local function presented_api_token()
    local scheme, token = string.match(ngx.var.http_authorization or "", "^(%S+) (%S+)$")
    if not scheme or string.lower(scheme) ~= "bearer" then
        return nil
    end
    if not token or string.sub(token, 1, #API_TOKEN_PREFIX) ~= API_TOKEN_PREFIX then
        return nil
    end
    return token
end

local function forward_exchanged(jwt, tenant)
    ngx.req.set_header("Authorization", jwt)
    ngx.var.tenant_id = tenant
    ngx.req.clear_header("Cookie")
    set_request_context()
    return limit_tenant(tenant)
end

local function refuse_api_token(failure, scope, unauthenticated)
    if failure == "unauthenticated" then
        ngx.header["Cache-Control"] = "no-store"
        return unauthenticated()
    end
    if failure == "missing_scope" then
        return errors.api_token_missing_scope(scope)
    end
    if failure == "rate_limited" then
        return errors.too_many_requests()
    end
    return errors.sql_api_unavailable()
end

function _M.api_token()
    local token = presented_api_token()
    if not token then
        return errors.sql_api_unauthorized()
    end

    local jwt, failure, tenant = exchange_api_token(token, SQL_API_SCOPE)
    if not jwt then
        return refuse_api_token(failure, SQL_API_SCOPE, errors.sql_api_unauthorized)
    end
    return forward_exchanged(jwt, tenant)
end

function _M.session_or_api_token()
    local token = presented_api_token()
    if not token then
        return _M.exchange()
    end

    local scope = v3_api_scope(ngx.req.get_method(), ngx.var.uri)
    local jwt, failure, tenant = exchange_api_token(token, scope)
    if not jwt then
        return refuse_api_token(failure, scope, errors.api_token_unauthorized)
    end
    return forward_exchanged(jwt, tenant)
end

function _M.bearer_or_api_token(resource_metadata_url, scope, resource)
    local token = presented_api_token()
    if not token then
        return _M.pass_bearer(resource_metadata_url, scope)
    end

    local jwt, failure, tenant = exchange_api_token(token, V3_MCP_SCOPE, resource)
    if not jwt then
        local metadata = resource_metadata_on_host(resource_metadata_url)
        return refuse_api_token(failure, V3_MCP_SCOPE, function()
            return errors.bearer_unauthorized(metadata, scope)
        end)
    end
    return forward_exchanged(jwt, tenant)
end

return _M
