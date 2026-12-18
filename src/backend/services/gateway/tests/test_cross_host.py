from __future__ import annotations

import json

from conftest import API_TOKEN_STUB, GW

HOST_A = "localhost"
HOST_B = "tenant-b.example"
UNKNOWN_HOST = "unknown.example"


def _token(key_id, secret):
    return f"iapi_v1_{key_id:032x}.{secret}" + "A" * (43 - len(secret))


def _session_request(client, sid, host):
    return client.request(f"{GW}/api/analytics/x", headers={"Cookie": f"__Host-sid={sid}", "Host": host})


def _token_request(client, token, host):
    return client.request(f"{GW}/api/v3/x", headers={"Authorization": f"Bearer {token}", "Host": host})


def _stub_hosts(client, token):
    _, _, body = client.request(f"{API_TOKEN_STUB}/calls")
    return json.loads(body)["hosts"].get(token, [])


def test_a_session_is_refused_on_the_host_of_another_tenant(client):
    sid = client.login()

    assert _session_request(client, sid, HOST_A)[0] == 200, "the session works on its own host"
    for host in (HOST_B, UNKNOWN_HOST):
        status, _, body = _session_request(client, sid, host)
        assert status == 401, f"the session of {HOST_A} on {host}: got {status} {body!r}"
    assert _session_request(client, sid, HOST_A)[0] == 200, "the refusal does not revoke the session"


def test_a_cached_session_grant_never_serves_another_host(client):
    sid = client.login()
    for _ in range(2):
        assert _session_request(client, sid, HOST_A)[0] == 200

    assert _session_request(client, sid, HOST_B)[0] == 401, "the grant cached for one host is not used on another"


def test_a_personal_token_is_refused_on_the_host_of_another_tenant(client):
    token = _token(900, "known-cross-host")

    for _ in range(2):
        assert _token_request(client, token, HOST_A)[0] == 200
    status, headers, _ = _token_request(client, token, HOST_B)

    assert status == 401, f"the token of tenant A on {HOST_B}: got {status}"
    assert headers["cache-control"] == "no-store"
    assert _stub_hosts(client, token) == [HOST_A, HOST_B], "one exchange per host, each naming its Host"
