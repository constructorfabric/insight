"""The HTTP transport every client of the stand's edge uses.

The edge in front of a cluster stand can reset a pooled connection before it
answers. A reset says nothing about the product, so a safe request tries again
on a fresh connection. A write does not: it may already have landed. A failed
connect sent nothing, so the inner transport retries it for every method.
"""

from __future__ import annotations

import time
from collections.abc import Callable, Sequence

import httpx

ATTEMPTS = 4
BACKOFF_S: tuple[float, ...] = (0.5, 1.0, 2.0)
SAFE_METHODS: frozenset[str] = frozenset({"GET", "HEAD", "OPTIONS"})
RESET_ERRORS: tuple[type[httpx.TransportError], ...] = (
    httpx.ReadError,
    httpx.RemoteProtocolError,
)


class RetryResetTransport(httpx.BaseTransport):
    def __init__(
        self,
        inner: httpx.BaseTransport | None = None,
        sleep: Callable[[float], None] = time.sleep,
    ) -> None:
        self._inner = inner or httpx.HTTPTransport(retries=ATTEMPTS - 1)
        self._sleep = sleep

    def handle_request(self, request: httpx.Request) -> httpx.Response:
        attempts = ATTEMPTS if request.method in SAFE_METHODS else 1
        for backoff_s in BACKOFF_S[: attempts - 1]:
            try:
                return self._inner.handle_request(request)
            except RESET_ERRORS:
                self._sleep(backoff_s)
        return self._inner.handle_request(request)

    def close(self) -> None:
        self._inner.close()


__all__: Sequence[str] = ("ATTEMPTS", "SAFE_METHODS", "RetryResetTransport")
