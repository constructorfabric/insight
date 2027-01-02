from __future__ import annotations

import base64
import json

from connector_tests import ConfigBuilder, HttpMocker, HttpRequest, HttpResponse, load_fixture, read_stream


def test_the_email_and_the_token_are_the_basic_credentials(http_mocker: HttpMocker) -> None:
    config = (
        ConfigBuilder()
        .with_field("confluence_instance_url", "https://wiki.example.com")
        .with_field("confluence_email", "bot@example.com")
        .with_field("confluence_api_token", "test-token")
        .build()
    )
    credentials = base64.b64encode(b"bot@example.com:test-token").decode()
    http_mocker.get(
        HttpRequest(
            "https://wiki.example.com/wiki/api/v2/spaces",
            query_params={"limit": "100"},
            headers={"Authorization": f"Basic {credentials}"},
        ),
        HttpResponse(body=json.dumps(load_fixture(__file__, "spaces.json")), status_code=200),
    )

    output = read_stream("wiki/confluence", "wiki_spaces", config)

    assert not output.errors
    assert [row.record.data["unique_key"] for row in output.records] == ["test-tenant-test-source-1001"]
