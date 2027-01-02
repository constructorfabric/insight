from __future__ import annotations

import json
import time

from conftest import GW_LIMITED, TENANT_ID, _compose

TENANT_RATE_RPS = 1
TENANT_RATE_BURST = 2
FLOOD = 12
RESOURCE_EXHAUSTED = "gts://gts.cf.core.errors.err.v1~cf.core.err.resource_exhausted.v1~"


def _token(key_id, secret):
    return f"iapi_v1_{key_id:032x}.{secret}" + "A" * (43 - len(secret))


def _host_of(token):
    return "tenant-b.example" if "tenantb" in token else "localhost"


def _sql(client, token):
    return client.request(
        f"{GW_LIMITED}/api/sql/query",
        headers={"Authorization": f"Bearer {token}", "Host": _host_of(token)},
        method="POST",
        data={"q": "select 1"},
    )


def _flood(client, token):
    return [_sql(client, token) for _ in range(FLOOD)]


def _wait_for_refill():
    time.sleep((TENANT_RATE_BURST + 1) / TENANT_RATE_RPS)


def test_a_tenant_over_its_rate_gets_a_canonical_429_with_retry_after(client):
    _wait_for_refill()
    responses = _flood(client, _token(500, "known-rate-tenanta"))

    statuses = [status for status, _, _ in responses]
    assert statuses[: TENANT_RATE_BURST + 1] == [200] * (TENANT_RATE_BURST + 1), statuses
    assert set(statuses) == {200, 429}, statuses
    _, headers, body = next(r for r in responses if r[0] == 429)
    assert headers["retry-after"] == "1"
    assert headers["cache-control"] == "no-store"
    assert headers["content-type"] == "application/problem+json"
    problem = json.loads(body)
    assert problem["type"] == RESOURCE_EXHAUSTED
    assert problem["status"] == 429
    assert problem["context"]["violations"][0]["retry_after_seconds"] == 1


def test_another_tenant_on_the_same_pod_never_sees_the_429s(client):
    _wait_for_refill()
    flooded = _flood(client, _token(501, "known-rate-tenanta2"))
    assert 429 in [status for status, _, _ in flooded]

    other = [_sql(client, _token(502, "known-rate-tenantb"))[0] for _ in range(TENANT_RATE_BURST + 1)]

    assert other == [200] * (TENANT_RATE_BURST + 1), "tenant B shares no bucket with tenant A"


def test_two_tokens_of_one_tenant_share_its_rate(client):
    _wait_for_refill()
    first = _flood(client, _token(503, "known-rate-tenantb-one"))
    assert 429 in [status for status, _, _ in first]

    assert _sql(client, _token(504, "known-rate-tenantb-two"))[0] == 429, "the limit is per tenant, not per token"


def test_a_session_tenant_is_limited_and_isolated_from_token_tenants(client):
    sid = client.login()
    _wait_for_refill()
    assert 429 in [status for status, _, _ in _flood(client, _token(505, "known-rate-tenanta3"))]

    def session_request():
        return client.request(f"{GW_LIMITED}/api/analytics/x", headers={"Cookie": f"__Host-sid={sid}"})

    session = [session_request() for _ in range(FLOOD)]
    statuses = [status for status, _, _ in session]
    assert statuses[: TENANT_RATE_BURST + 1] == [200] * (TENANT_RATE_BURST + 1), statuses
    assert 429 in statuses, f"session tenant {TENANT_ID} has its own bucket and its own limit"


def test_an_unverified_oauth_bearer_is_never_rate_limited_by_tenant(client):
    statuses = [
        client.request(
            f"{GW_LIMITED}/mcp/v3",
            headers={"Authorization": "Bearer opaque-oauth-tenantb", "Content-Type": "application/json"},
            method="POST",
            data={"jsonrpc": "2.0", "id": 1, "method": "tools/list"},
        )[0]
        for _ in range(FLOOD)
    ]

    assert statuses == [200] * FLOOD, statuses


def test_a_tenant_gets_through_again_after_retry_after(client):
    token = _token(506, "known-rate-tenanta4")
    _wait_for_refill()
    responses = _flood(client, token)
    retry_after = int(next(h for s, h, _ in responses if s == 429)["retry-after"])

    time.sleep(retry_after)

    assert _sql(client, token)[0] == 200


def test_an_exchange_without_a_valid_tenant_is_logged_and_not_limited(client):
    statuses = [status for status, _, _ in _flood(client, _token(507, "known-rate-badtenant"))]

    assert statuses == [200] * FLOOD, statuses
    logs = _compose("logs", "--no-color", "gateway-limited", check=False).stdout
    assert "returned no valid X-Gateway-Tenant" in logs
