from __future__ import annotations

import base64
import json

from connector_tests import ConfigBuilder, HttpMocker, HttpRequest, HttpResponse, load_fixture, read_stream


def test_the_api_key_is_the_basic_user_name(http_mocker: HttpMocker) -> None:
    config = ConfigBuilder().with_field("cursor_api_key", "test-key").build()
    credentials = base64.b64encode(b"test-key:").decode()
    http_mocker.get(
        HttpRequest("https://api.cursor.com/teams/members", headers={"Authorization": f"Basic {credentials}"}),
        HttpResponse(body=json.dumps(load_fixture(__file__, "members.json")), status_code=200),
    )

    output = read_stream("ai/cursor", "cursor_members", config)

    assert not output.errors
    assert [row.record.data["unique_key"] for row in output.records] == ["test-tenant-test-source-user_1"]
