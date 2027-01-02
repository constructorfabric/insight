"""Zoom joined-meetings connector test config builder."""

from __future__ import annotations

import json

from connector_tests import ConfigBuilder, HttpRequest, HttpResponse

API_URL = "https://api.zoom.us/v2"
TOKEN_URL = "https://zoom.us/oauth/token"
FROZEN_NOW = "2026-07-01T00:00:00Z"


class ZoomConfigBuilder(ConfigBuilder):
    def __init__(self) -> None:
        super().__init__()
        self._config.update(
            {
                "zoom_account_id": "test-account",
                "zoom_client_id": "test-client",
                "zoom_client_secret": "test-secret",
                "page_size": 100,
            }
        )


def mock_token(http_mocker) -> None:
    http_mocker.post(
        HttpRequest(TOKEN_URL, body="grant_type=account_credentials&account_id=test-account"),
        HttpResponse(
            body=json.dumps({"access_token": "test-bearer", "token_type": "bearer", "expires_in": 3600}),
            status_code=200,
        ),
    )
