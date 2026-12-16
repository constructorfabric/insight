local cjson = require("cjson.safe")

local _M = {}

-- Canonical error `type` URNs (toolkit CanonicalError::gts_type()).
local TYPE_UNAUTHENTICATED =
    "gts://gts.cf.core.errors.err.v1~cf.core.err.unauthenticated.v1~"
local TYPE_SERVICE_UNAVAILABLE =
    "gts://gts.cf.core.errors.err.v1~cf.core.err.service_unavailable.v1~"

local TYPE_PERMISSION_DENIED =
    "gts://gts.cf.core.errors.err.v1~cf.core.err.permission_denied.v1~"

local TYPE_RESOURCE_EXHAUSTED =
    "gts://gts.cf.core.errors.err.v1~cf.core.err.resource_exhausted.v1~"

local TENANT_RATE_RESOURCE = "gts.cf.insight.gateway.tenant_rate.v1~"

local RETRY_AFTER = 5
local RATE_LIMIT_RETRY_AFTER = 1

local function problem(status, ptype, title, detail, context)
    ngx.status = status
    ngx.header["Content-Type"] = "application/problem+json"
    ngx.say(cjson.encode({
        type = ptype,
        title = title,
        status = status,
        detail = detail,
        context = context,
    }))
    return ngx.exit(status)
end

function _M.unauthorized()
    ngx.header["WWW-Authenticate"] = 'Session realm="insight"'
    return problem(
        401,
        TYPE_UNAUTHENTICATED,
        "Unauthenticated",
        "No valid session; authenticate at /auth/login.",
        { reason = "no_session" }
    )
end

function _M.bearer_unauthorized(resource_metadata_url, scope)
    local required_scope = scope or "mcp:query"
    local challenge = 'Bearer scope="' .. required_scope .. '"'
    if resource_metadata_url then
        challenge = 'Bearer resource_metadata="' .. resource_metadata_url
            .. '", scope="' .. required_scope .. '"'
    end
    ngx.header["WWW-Authenticate"] = challenge
    return problem(
        401,
        TYPE_UNAUTHENTICATED,
        "Unauthenticated",
        "A valid bearer token is required.",
        { reason = "invalid_bearer" }
    )
end

function _M.sql_api_unauthorized()
    ngx.header["WWW-Authenticate"] = "Bearer"
    ngx.header["Cache-Control"] = "no-store"
    return problem(
        401,
        TYPE_UNAUTHENTICATED,
        "Unauthenticated",
        "Authentication required",
        { reason = "INVALID_INSTANCE_TOKEN" }
    )
end

function _M.api_token_unauthorized()
    ngx.header["WWW-Authenticate"] = "Bearer"
    ngx.header["Cache-Control"] = "no-store"
    return problem(
        401,
        TYPE_UNAUTHENTICATED,
        "Unauthenticated",
        "The personal API token is not valid.",
        { reason = "invalid_api_token" }
    )
end

function _M.api_token_missing_scope(scope)
    ngx.header["WWW-Authenticate"] = 'Bearer error="insufficient_scope", scope="' .. scope .. '"'
    ngx.header["Cache-Control"] = "no-store"
    return problem(
        403,
        TYPE_PERMISSION_DENIED,
        "Forbidden",
        "The personal API token does not hold the scope this route needs.",
        { reason = "insufficient_scope", scope = scope }
    )
end

function _M.too_many_requests()
    ngx.header["Retry-After"] = tostring(RATE_LIMIT_RETRY_AFTER)
    ngx.header["Cache-Control"] = "no-store"
    return problem(
        429,
        TYPE_RESOURCE_EXHAUSTED,
        "Too Many Requests",
        "Too many token lookups from this address; retry shortly.",
        { retry_after_seconds = RATE_LIMIT_RETRY_AFTER }
    )
end

-- Same shape as a canonical resource_exhausted problem from the services.
function _M.tenant_rate_limited()
    ngx.header["Retry-After"] = tostring(RATE_LIMIT_RETRY_AFTER)
    ngx.header["Cache-Control"] = "no-store"
    return problem(
        429,
        TYPE_RESOURCE_EXHAUSTED,
        "Resource Exhausted",
        "This tenant sent too many requests; retry shortly.",
        {
            resource_type = TENANT_RATE_RESOURCE,
            violations = {
                {
                    subject = "api_requests",
                    description = "the request rate of the tenant is spent",
                    retry_after_seconds = RATE_LIMIT_RETRY_AFTER,
                },
            },
        }
    )
end

function _M.unavailable(detail)
    ngx.header["Retry-After"] = tostring(RETRY_AFTER)
    return problem(
        503,
        TYPE_SERVICE_UNAVAILABLE,
        "Service Unavailable",
        detail or "The authentication service is unavailable.",
        { retry_after_seconds = RETRY_AFTER }
    )
end

function _M.sql_api_unavailable()
    ngx.header["Cache-Control"] = "no-store"
    return _M.unavailable()
end

return _M
