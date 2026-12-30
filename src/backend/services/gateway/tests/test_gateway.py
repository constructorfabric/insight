from __future__ import annotations

import base64
import json
import re
import time
from concurrent.futures import ThreadPoolExecutor

import pytest
from conftest import API_TOKEN_STUB, AUTHENTICATOR, AUTHZ_CACHE_MAX_AGE, GW

API_TOKEN_MISS_RPS = 10
API_TOKEN_MISS_BURST = 20

ROUTES = ["/api/analytics", "/api/identity", "/api/authenticator/v1"]
UUID_V7 = re.compile(r"^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")

UNAUTHENTICATED_TYPE = "gts://gts.cf.core.errors.err.v1~cf.core.err.unauthenticated.v1~"
SERVICE_UNAVAILABLE_TYPE = "gts://gts.cf.core.errors.err.v1~cf.core.err.service_unavailable.v1~"


def _b64url_json(segment):
    segment += "=" * (-len(segment) % 4)
    return json.loads(base64.urlsafe_b64decode(segment))


def test_no_cookie_401_on_every_route(client):
    for route in ROUTES:
        status, headers, _ = client.request(f"{GW}{route}/x")
        assert status == 401, f"{route}: got {status}"
        assert "www-authenticate" in headers, route


def test_401_body_is_canonical_problem(client):
    _, headers, body = client.request(f"{GW}/api/analytics/x")
    assert "problem+json" in headers.get("content-type", "")
    prob = json.loads(body)
    assert prob["type"] == UNAUTHENTICATED_TYPE
    assert prob["title"] == "Unauthenticated"
    assert prob["status"] == 401


def test_login_injects_verifiable_jwt_and_applies_hygiene(client):
    sid = client.login()
    resp = client.request(
        f"{GW}/api/analytics/data",
        headers={
            "Cookie": f"__Host-sid={sid}; keep=1",
            "Authorization": "Bearer FORGED",
            "X-Correlation-Id": "forged-corr",
            "X-Tenant-Id": "00000000-0000-0000-0000-00000000000b",
            "X-Source-Id": "forged-source",
        },
    )
    status, _, body = resp
    assert status == 200, f"got {status}"
    echoed = json.loads(body)["headers"]

    auth = echoed.get("authorization", "")
    assert auth.startswith("Bearer ") and auth != "Bearer FORGED", auth
    header, claims = auth.split(" ", 1)[1].split(".")[:2]
    assert _b64url_json(header)["alg"] == "ES256"
    assert "sub" in _b64url_json(claims)

    assert "__Host-sid" not in echoed.get("cookie", "")
    assert "keep=1" in echoed.get("cookie", "")

    corr = echoed.get("x-correlation-id", "")
    assert corr and corr != "forged-corr"
    assert UUID_V7.match(corr), corr

    assert "x-tenant-id" not in echoed, "a client must not name the tenant"
    assert "x-source-id" not in echoed, "a client must not name the source"


def test_correlation_ids_are_unique_per_request(client):
    sid = client.login()
    seen = set()
    for _ in range(3):
        _, _, body = client.request(f"{GW}/api/analytics/data", headers={"Cookie": f"__Host-sid={sid}"})
        seen.add(json.loads(body)["headers"].get("x-correlation-id"))
    assert len(seen) == 3, seen


def test_jwks_served_by_authenticator_not_gateway(client):
    status, _, body = client.request(f"{AUTHENTICATOR}/.well-known/jwks.json")
    assert status == 200, f"got {status}"
    assert "keys" in json.loads(body)


def test_spa_passthrough_on_root(client):
    status, _, body = client.request(f"{GW}/")
    assert status == 200 and json.loads(body)["path"] == "/"


def test_internal_and_unmatched_api_are_404(client):
    assert client.request(f"{GW}/internal/anything")[0] == 404
    assert client.request(f"{GW}/api/v1/nope")[0] == 404


def test_authenticator_route_reaches_only_its_v1_api(client):
    cookie = {"Cookie": f"__Host-sid={client.login()}"}
    for method, path in (
        ("DELETE", "/api/authenticator/auth/admin/users/x/sessions"),
        ("GET", "/api/authenticator/auth/csrf"),
        ("GET", "/api/authenticator/internal/authz"),
        ("GET", "/api/authenticator/internal/api-token/authz"),
        ("GET", "/api/authenticatorinternal/authz"),
        ("GET", "/api/authenticatorinternal/api-token/authz"),
        ("GET", "/api/authenticator//internal/authz"),
        ("GET", "/api/authenticator/internal"),
        ("GET", "/api/authenticator/v1"),
        ("GET", "/api/authenticator"),
    ):
        assert client.request(f"{GW}{path}", method=method)[0] == 404, path
        assert client.request(f"{GW}{path}", headers=cookie, method=method)[0] == 404, path
    assert client.request(f"{GW}/api/identity/internal/persons/by-email-override", headers=cookie)[0] == 200
    status, _, body = client.request(f"{GW}/api/authenticator/v1/api-tokens", headers=cookie)
    assert status == 200, f"got {status}"
    assert json.loads(body)["path"] == "/v1/api-tokens"


class TestAuthenticatorDown:
    def test_cached_cookie_still_served(self, client, session_sid, authenticator_down):
        status, _, _ = client.request(f"{GW}/api/analytics/x", headers={"Cookie": f"__Host-sid={session_sid}"})
        assert status == 200, f"got {status}"

    def test_cold_cookie_fails_closed(self, client, authenticator_down):
        status, headers, body = client.request(
            f"{GW}/api/analytics/x", headers={"Cookie": "__Host-sid=cold-never-seen"}
        )
        assert status == 503, f"got {status}"
        assert "retry-after" in headers
        prob = json.loads(body)
        assert prob["type"] == SERVICE_UNAVAILABLE_TYPE
        assert prob["context"]["retry_after_seconds"] == 5


def test_revocation_within_cache_window(client, session_sid):
    logout = client.request(
        f"{GW}/auth/logout",
        headers={"Cookie": f"__Host-sid={session_sid}", "X-CSRF-Token": client.csrf_token(session_sid)},
        method="POST",
    )
    assert logout[0] == 200, f"logout got {logout[0]}"
    deadline = time.monotonic() + AUTHZ_CACHE_MAX_AGE + 5
    status = None
    while time.monotonic() < deadline:
        status, _, _ = client.request(f"{GW}/api/analytics/x", headers={"Cookie": f"__Host-sid={session_sid}"})
        if status == 401:
            break
        time.sleep(1)
    assert status == 401, f"revoked session still {status} after {AUTHZ_CACHE_MAX_AGE + 5}s"


def test_dead_upstream_5xx(client, echo_down):
    sid = client.login()
    status, _, _ = client.request(f"{GW}/api/analytics/x", headers={"Cookie": f"__Host-sid={sid}"})
    # Connection refused -> 502; unroutable (killed container) -> 504 at the
    # bounded proxy_connect_timeout. Either is the fail-fast dead-upstream path.
    assert status in (502, 504), f"got {status}"


def _stub_calls(client, token=None):
    _, _, body = client.request(f"{API_TOKEN_STUB}/calls")
    calls = json.loads(body)
    return calls["total"] if token is None else calls["by_token"].get(token, 0)


def _sql(client, token):
    return client.request(
        f"{GW}/api/sql/query",
        headers={"Authorization": f"Bearer {token}", "Cookie": "__Host-sid=ignored; keep=1"},
        method="POST",
        data={"q": "select 1"},
    )


def _token(key_id, secret):
    return f"iapi_v1_{key_id:032x}.{secret}" + "A" * (43 - len(secret))


def test_personal_token_is_exchanged_for_a_jwt(client):
    token = _token(1, "known-exchange")
    status, _, body = _sql(client, token)
    assert status == 200, f"got {status}"
    echoed = json.loads(body)["headers"]
    assert echoed["authorization"] == f"Bearer stub-jwt-for.{token}"
    assert "cookie" not in echoed
    assert UUID_V7.match(echoed.get("x-correlation-id", ""))


def test_personal_token_second_request_is_a_cache_hit(client):
    token = _token(2, "known-cached")
    assert _sql(client, token)[0] == 200
    assert _sql(client, token)[0] == 200
    assert _stub_calls(client, token) == 1


def test_tokens_with_different_key_ids_never_share_a_cache_entry(client):
    first = _token(6, "known-shared-secret")
    second = _token(7, "known-shared-secret")
    assert _sql(client, first)[0] == 200
    status, _, body = _sql(client, second)
    assert status == 200, f"got {status}"
    assert json.loads(body)["headers"]["authorization"] == f"Bearer stub-jwt-for.{second}"
    assert _stub_calls(client, second) == 1


def test_a_personal_token_outside_the_format_is_401_without_an_exchange(client):
    token = "iapi_" + "H" * 40
    status, headers, _ = _sql(client, token)
    assert status == 401, f"got {status}"
    assert headers["www-authenticate"] == "Bearer"
    assert _stub_calls(client, token) == 0


def test_refused_personal_token_is_401_and_asked_again(client):
    token = _token(3, "refused")
    for attempt in (1, 2):
        status, headers, body = _sql(client, token)
        assert status == 401, f"got {status}"
        assert headers["www-authenticate"] == "Bearer"
        assert headers["cache-control"] == "no-store"
        assert json.loads(body)["type"] == UNAUTHENTICATED_TYPE
        assert _stub_calls(client, token) == attempt


@pytest.mark.parametrize("authorization", [None, "Bearer static-token-" + "D" * 20, "Basic dXNlcjpwYXNz"])
def test_the_sql_api_without_a_personal_token_is_401_before_the_upstream(client, authorization):
    before = _stub_calls(client)
    headers = {"Cookie": "__Host-sid=ignored"}
    if authorization is not None:
        headers["Authorization"] = authorization
    status, response_headers, body = client.request(
        f"{GW}/api/sql/query", headers=headers, method="POST", data={"q": "select 1"}
    )
    assert status == 401, f"{authorization!r}: got {status}"
    assert response_headers["www-authenticate"] == "Bearer"
    assert response_headers["cache-control"] == "no-store"
    problem = json.loads(body)
    assert "headers" not in problem, f"{authorization!r}: the upstream answered"
    assert problem["type"] == UNAUTHENTICATED_TYPE
    assert problem["context"]["reason"] == "INVALID_API_TOKEN"
    assert _stub_calls(client) == before


def _resources_asked(client, token):
    _, _, body = client.request(f"{API_TOKEN_STUB}/calls")
    return json.loads(body)["resources"].get(token, [])


def _scopes_asked(client, token):
    _, _, body = client.request(f"{API_TOKEN_STUB}/calls")
    return json.loads(body)["scopes"].get(token, [])


def _v3(client, token, path="/api/v3/v1/dashboards", method="GET"):
    return client.request(
        f"{GW}{path}",
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
        method=method,
        data={} if method != "GET" else None,
    )


def _mcp_v3(client, authorization):
    return client.request(
        f"{GW}/mcp/v3",
        headers={"Authorization": authorization, "Content-Type": "application/json"},
        method="POST",
        data={"jsonrpc": "2.0", "id": 1, "method": "tools/list"},
    )


def test_a_personal_token_opens_the_v3_api_as_a_gateway_jwt(client):
    token = _token(20, "known-v3-api")
    status, _, body = _v3(client, token)
    assert status == 200, f"got {status}"
    echoed = json.loads(body)
    assert echoed["headers"]["authorization"] == f"Bearer stub-jwt-for.{token}"
    assert echoed["path"].startswith("/v3/v1/dashboards"), echoed["path"]
    assert _resources_asked(client, token) == [""]


@pytest.mark.parametrize(
    ("path", "upstream_path"),
    [("/api/v3", "/v3"), ("/api/v3/", "/v3/"), ("/api/v3/v1/dashboards", "/v3/v1/dashboards")],
)
def test_the_v3_api_reaches_the_upstream_under_the_rewritten_prefix(client, path, upstream_path):
    status, _, body = _v3(client, _token(20, "known-v3-api"), path=path)
    assert status == 200, f"{path}: got {status}"
    assert json.loads(body)["path"] == upstream_path, f"{path}: upstream got {json.loads(body)['path']}"


def test_the_v3_api_without_a_personal_token_still_needs_a_session(client):
    status, headers, _ = client.request(f"{GW}/api/v3/v1/dashboards")
    assert status == 401, f"got {status}"
    assert headers["www-authenticate"] == 'Session realm="insight"'


def test_a_refused_personal_token_on_the_v3_api_is_a_bearer_401(client):
    token = _token(21, "refused-v3-api")
    status, headers, body = _v3(client, token)
    assert status == 401, f"got {status}"
    assert headers["www-authenticate"] == "Bearer"
    assert headers["cache-control"] == "no-store"
    assert json.loads(body)["context"]["reason"] == "invalid_api_token"


def test_a_personal_token_opens_the_v3_mcp_server_with_a_token_for_that_resource(client):
    token = _token(22, "known-v3-mcp")
    status, _, body = _mcp_v3(client, f"Bearer {token}")
    assert status == 200, f"got {status}"
    echoed = json.loads(body)["headers"]
    assert echoed["authorization"] == f"Bearer stub-jwt-for.{token}./mcp/v3"
    assert _resources_asked(client, token) == ["/mcp/v3"]


def test_an_oauth_bearer_reaches_the_v3_mcp_server_without_an_exchange(client):
    before = _stub_calls(client)
    status, _, body = _mcp_v3(client, "Bearer oauth-access-token")
    assert status == 200, f"got {status}"
    assert json.loads(body)["headers"]["authorization"] == "Bearer oauth-access-token"
    assert _stub_calls(client) == before


def test_a_refused_personal_token_on_the_v3_mcp_server_gets_its_challenge(client):
    token = _token(23, "refused-v3-mcp")
    status, headers, _ = _mcp_v3(client, f"Bearer {token}")
    assert status == 401, f"got {status}"
    assert 'scope="mcp:author"' in headers["www-authenticate"]


def test_one_token_gets_a_separate_exchange_for_each_resource(client):
    token = _token(24, "known-two-resources")
    assert _v3(client, token)[0] == 200
    assert _mcp_v3(client, f"Bearer {token}")[0] == 200
    assert _v3(client, token)[0] == 200
    assert _mcp_v3(client, f"Bearer {token}")[0] == 200
    assert sorted(_resources_asked(client, token)) == ["", "/mcp/v3"]


@pytest.mark.parametrize(
    ("method", "path", "scope"),
    [
        ("GET", "/api/v3/v1/dashboards", "v3:api"),
        ("PUT", "/api/v3/v1/dashboards/d-1", "v3:api"),
        ("POST", "/api/v3/v1/metrics/m-1/run", "v3:api"),
        ("GET", "/api/v3/v1/datasets/commits", "v3:api"),
        ("GET", "/api/v3/v1/datasets/commits/records", "v3:api"),
        ("PUT", "/api/v3/v1/datasets/commits", "v3:data-write"),
        ("DELETE", "/api/v3/v1/datasets/commits", "v3:data-write"),
        ("POST", "/api/v3/v1/raw-data", "v3:data-write"),
        ("POST", "/api/v3/v1/raw-data/batch", "v3:data-write"),
        ("POST", "/api/v3/v1/raw-data-archive", "v3:api"),
    ],
)
def test_each_v3_route_asks_for_the_scope_of_what_it_does(client, method, path, scope):
    token = _token(abs(hash((method, path))) % 10**9 + 100, "known-scope")
    status, _, _ = _v3(client, token, path, method)
    assert status == 200, f"{method} {path}: got {status}"
    assert _scopes_asked(client, token) == [scope], f"{method} {path}"


def test_each_surface_asks_for_its_own_scope(client):
    token = _token(30, "known-surfaces")
    assert _sql(client, token)[0] == 200
    assert _mcp_v3(client, f"Bearer {token}")[0] == 200
    assert _scopes_asked(client, token) == ["sql:read", "v3:mcp"]


def test_a_token_without_the_route_scope_is_403_and_asked_again(client):
    token = _token(31, "sqlonly-v3")
    assert _sql(client, token)[0] == 200
    for attempt in (1, 2):
        status, headers, body = _v3(client, token)
        assert status == 403, f"got {status}"
        assert headers["cache-control"] == "no-store"
        assert 'error="insufficient_scope"' in headers["www-authenticate"]
        problem = json.loads(body)
        assert problem["context"] == {"reason": "insufficient_scope", "scope": "v3:api"}
        assert _scopes_asked(client, token) == ["sql:read"] + ["v3:api"] * attempt


def test_a_token_without_the_mcp_scope_is_403_on_the_v3_mcp_server(client):
    token = _token(32, "sqlonly-mcp")
    status, _, body = _mcp_v3(client, f"Bearer {token}")
    assert status == 403, f"got {status}"
    assert json.loads(body)["context"]["scope"] == "v3:mcp"


def _assert_sql_api_unavailable(response):
    status, headers, body = response
    assert status == 503, f"got {status}"
    assert headers["cache-control"] == "no-store"
    assert "retry-after" in headers
    problem = json.loads(body)
    assert problem["type"] == SERVICE_UNAVAILABLE_TYPE
    assert problem["detail"] == "The authentication service is unavailable."


def test_exchange_failure_is_a_no_store_503(client):
    _assert_sql_api_unavailable(_sql(client, _token(4, "unavailable")))


def test_unreachable_exchange_is_a_503_without_its_error(client, api_token_stub_down):
    response = _sql(client, _token(5, "known-unreachable"))
    _assert_sql_api_unavailable(response)
    assert b"api-token-stub" not in response[2]


def test_unknown_token_flood_is_429_and_auth_stays_open(client):
    sid = client.login()
    with ThreadPoolExecutor(max_workers=4) as pool:
        responses = list(pool.map(lambda i: _sql(client, _token(1000 + i, "flood")), range(80)))
    statuses = [status for status, _, _ in responses]
    assert 429 in statuses, statuses
    assert set(statuses) <= {401, 429}, statuses
    _, headers, body = next(response for response in responses if response[0] == 429)
    assert headers["cache-control"] == "no-store"
    assert json.loads(body)["status"] == 429
    assert client.request(f"{GW}/auth/csrf", headers={"Cookie": f"__Host-sid={sid}"})[0] == 200
    time.sleep((API_TOKEN_MISS_BURST + 1) / API_TOKEN_MISS_RPS)


BATCH_BODY_CAP_BYTES = 9437184
DEFAULT_BODY_CAP_BYTES = 1048576


def _v3_body(client, token, path, size):
    status, _, _ = client.request(
        f"{GW}{path}",
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
        method="POST",
        data=b" " * size,
    )
    return status


@pytest.mark.parametrize(
    ("path", "size", "status"),
    [
        ("/api/v3/v1/raw-data/batch", BATCH_BODY_CAP_BYTES, 200),
        ("/api/v3/v1/raw-data/batch", BATCH_BODY_CAP_BYTES + 1, 413),
        ("/api/v3/v1/raw-data/batch?dataset=commits", BATCH_BODY_CAP_BYTES, 200),
        ("/api/v3/v1/raw-data", DEFAULT_BODY_CAP_BYTES + 1, 413),
        ("/api/v3/v1/raw-data/batch/other", DEFAULT_BODY_CAP_BYTES + 1, 413),
    ],
)
def test_only_the_batch_ingest_path_takes_a_body_over_the_default_cap(client, path, size, status):
    token = _token(abs(hash((path, size))) % 10**9 + 200, "known-data-write")
    assert _v3_body(client, token, path, size) == status, f"{path} with {size} bytes"
