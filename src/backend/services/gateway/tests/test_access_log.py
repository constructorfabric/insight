from __future__ import annotations

import json
import time

import pytest
from conftest import GW, TENANT_ID, _compose

STUB_TENANT_A = "00000000-0000-4000-8000-00000000000a"
STUB_TENANT_B = "00000000-0000-4000-8000-00000000000b"
LOG_WAIT_S = 10


def _token(key_id, secret):
    return f"iapi_v1_{key_id:032x}.{secret}" + "A" * (43 - len(secret))


def _sql(client, token, host=None):
    headers = {"Authorization": f"Bearer {token}"}
    if host:
        headers["Host"] = host
    return client.request(f"{GW}/api/sql/query", headers=headers, method="POST", data={"q": "select 1"})


def _correlation_id(response):
    status, _, body = response
    assert status == 200, f"got {status}"
    return json.loads(body)["headers"]["x-correlation-id"]


def _access_log_line(correlation_id):
    deadline = time.monotonic() + LOG_WAIT_S
    while time.monotonic() < deadline:
        logs = _compose("logs", "--no-color", "--no-log-prefix", "gateway", check=False).stdout
        for line in logs.splitlines():
            if correlation_id not in line or not line.startswith("{"):
                continue
            return json.loads(line)
        time.sleep(0.5)
    pytest.fail(f"no access log line for correlation id {correlation_id}")


def test_a_session_request_logs_the_tenant_of_its_jwt(client):
    sid = client.login()

    for attempt in ("exchange", "cache hit"):
        corr = _correlation_id(client.request(f"{GW}/api/analytics/x", headers={"Cookie": f"__Host-sid={sid}"}))
        line = _access_log_line(corr)
        assert line["tenant_id"] == TENANT_ID, attempt
        assert line["host"] == "localhost", attempt


def test_each_personal_token_logs_only_its_own_tenant(client):
    token_a = _token(40, "known-log-tenanta")
    token_b = _token(41, "known-log-tenantb")

    for attempt in ("exchange", "cache hit"):
        line_a = _access_log_line(_correlation_id(_sql(client, token_a)))
        line_b = _access_log_line(_correlation_id(_sql(client, token_b, host="tenant-b.example")))
        assert (line_a["tenant_id"], line_b["tenant_id"]) == (STUB_TENANT_A, STUB_TENANT_B), attempt


def test_the_logged_host_is_the_requested_host(client):
    token = _token(42, "known-log-host")

    line = _access_log_line(_correlation_id(_sql(client, token, host="tenant-a.example.test")))

    assert line["host"] == "tenant-a.example.test"
    assert line["tenant_id"] == STUB_TENANT_A, "the Host never names the tenant"


def test_a_malformed_exchange_tenant_logs_an_empty_tenant(client):
    token = _token(43, "known-log-badtenant")

    line = _access_log_line(_correlation_id(_sql(client, token)))

    assert line["tenant_id"] == ""


def test_an_unverified_oauth_bearer_logs_an_empty_tenant(client):
    response = client.request(
        f"{GW}/mcp/v3",
        headers={
            "Authorization": "Bearer oauth-access-token",
            "Content-Type": "application/json",
            "X-Gateway-Tenant": STUB_TENANT_B,
            "X-Tenant-Id": STUB_TENANT_B,
        },
        method="POST",
        data={"jsonrpc": "2.0", "id": 1, "method": "tools/list"},
    )

    assert _access_log_line(_correlation_id(response))["tenant_id"] == ""
