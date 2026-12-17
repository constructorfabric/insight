"""Meta-tests for the stand transport — no stand, no network."""

from __future__ import annotations

import socket
import struct
import threading
from collections.abc import Iterator

import httpx
import pytest
from insight_stand.transport import ATTEMPTS, RetryResetTransport

OK = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok"


def _flaky(resets: int) -> tuple[httpx.MockTransport, list[str]]:
    calls: list[str] = []

    def handler(request: httpx.Request) -> httpx.Response:
        calls.append(request.method)
        if len(calls) <= resets:
            raise httpx.ReadError("Connection reset by peer", request=request)
        return httpx.Response(400)

    return httpx.MockTransport(handler), calls


@pytest.mark.parametrize(
    ("method", "resets", "expected_calls"),
    [
        ("GET", 0, 1),
        ("GET", 1, 2),
        ("GET", ATTEMPTS - 1, ATTEMPTS),
        ("HEAD", 1, 2),
    ],
)
def test_a_safe_request_survives_resets_below_the_attempt_limit(
    method: str, resets: int, expected_calls: int
) -> None:
    inner, calls = _flaky(resets)
    with httpx.Client(transport=RetryResetTransport(inner, sleep=lambda _: None)) as client:
        response = client.request(method, "http://stand/api/analytics/v1/usage/actions")

    assert response.status_code == 400, f"{method} after {resets} resets"
    assert len(calls) == expected_calls, f"{method} after {resets} resets made {calls}"


def test_a_safe_request_fails_once_every_attempt_is_reset() -> None:
    inner, calls = _flaky(ATTEMPTS)
    with (
        httpx.Client(transport=RetryResetTransport(inner, sleep=lambda _: None)) as client,
        pytest.raises(httpx.ReadError),
    ):
        client.get("http://stand/api/analytics/v1/usage/actions")

    assert len(calls) == ATTEMPTS


@pytest.mark.parametrize("method", ["POST", "PUT", "PATCH", "DELETE"])
def test_a_write_is_never_sent_twice(method: str) -> None:
    inner, calls = _flaky(1)
    with (
        httpx.Client(transport=RetryResetTransport(inner, sleep=lambda _: None)) as client,
        pytest.raises(httpx.ReadError),
    ):
        client.request(method, "http://stand/api/v3/v1/dashboards")

    assert calls == [method]


@pytest.fixture
def edge_that_resets_a_reused_connection() -> Iterator[str]:
    """Answers the first request on a connection, resets the second."""
    listener = socket.create_server(("127.0.0.1", 0))
    listener.settimeout(5)
    connections: list[int] = []

    def serve(conn: socket.socket) -> None:
        with conn:
            conn.recv(65536)
            conn.sendall(OK)
            if len(connections) > 1:
                return
            conn.recv(65536)
            conn.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))

    def accept() -> None:
        while True:
            try:
                conn, _ = listener.accept()
            except OSError:
                return
            connections.append(1)
            threading.Thread(target=serve, args=(conn,), daemon=True).start()

    threading.Thread(target=accept, daemon=True).start()
    yield f"http://127.0.0.1:{listener.getsockname()[1]}"
    listener.close()


def test_a_reset_pooled_connection_is_replaced_by_a_fresh_one(
    edge_that_resets_a_reused_connection: str,
) -> None:
    url = f"{edge_that_resets_a_reused_connection}/api/analytics/v1/usage/actions"
    with httpx.Client(transport=RetryResetTransport(sleep=lambda _: None), timeout=5) as client:
        first = client.get(url)
        second = client.get(url)

    assert (first.status_code, second.status_code) == (200, 200)
