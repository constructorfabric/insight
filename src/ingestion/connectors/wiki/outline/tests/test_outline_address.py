"""Mock-server tests for the address that the `outline_instance_url` field gives."""

from __future__ import annotations

import json

import pytest
from connector_tests import ConfigBuilder, HttpMocker, HttpRequest, HttpResponse, read_stream

_COLLECTION = {"id": "c-1", "name": "Handbook", "url": "/collection/handbook", "createdAt": "2026-01-01T00:00:00Z"}


@pytest.mark.parametrize(
    "address",
    [
        "https://wiki.example.com",
        "https://wiki.example.com/",
        "https://wiki.example.com/api",
        "https://wiki.example.com/api/",
    ],
)
def test_every_form_of_the_address_reaches_the_same_api(http_mocker: HttpMocker, address: str) -> None:
    config = (
        ConfigBuilder()
        .with_field("outline_instance_url", address)
        .with_field("outline_api_token", "test-token")
        .with_field("outline_start_date", "2026-01-01")
        .build()
    )
    http_mocker.post(
        HttpRequest("https://wiki.example.com/api/collections.list", body={"limit": 100}),
        HttpResponse(body=json.dumps({"data": [_COLLECTION]}), status_code=200),
    )

    output = read_stream("wiki/outline", "wiki_spaces", config)

    assert not output.errors, address
    assert [row.record.data["url"] for row in output.records] == ["https://wiki.example.com/collection/handbook"]
