from datetime import datetime

import pytest
from airbyte_cdk.models import SyncMode
from conftest import URL
from requests_mock import Mocker
from source_sonarqube.api import Client, Object
from source_sonarqube.source import Catalogue, ProjectData

MODE = SyncMode.incremental
LATER = "Sat, 04 Jan 2025 12:00:00 GMT"


@pytest.mark.parametrize(
    ("group", "identifier", "path", "record"),
    [("issues", "issue", "issues/changelog", "issue_history"), ("hotspots", "h", "hotspots/show", "hotspot_review")],
)
@pytest.mark.parametrize("status", [403, 404])
def test_denied_detail_retries_only_the_pending_key_after_the_overlap(
    client: Client,
    api: dict[str, Object],
    requests_mock: Mocker,
    group: str,
    identifier: str,
    path: str,
    record: str,
    status: int,
) -> None:
    requests_mock.get(URL + "project_pull_requests/list", json={"pullRequests": []})
    requests_mock.get(URL + path, status_code=status)
    stream = ProjectData(client)
    list(stream.read_records(MODE))
    cursor = stream.state["projects"]["sample"]["scopes"]["branch:main"]
    assert group + ":" + identifier not in cursor["recent"]
    assert cursor["started"] is None
    requests_mock.get(URL + "issues/search", json=api["issues/search"], headers={"Date": LATER})
    requests_mock.get(
        URL + group + "/search?" + group + "=" + identifier, json=api[group + "/search"], headers={"Date": LATER}
    )
    requests_mock.get(URL + path, json=api[path])
    requests_mock.reset_mock()
    resumed = ProjectData(client)
    resumed.state = stream.state
    records = list(resumed.read_records(MODE))
    assert sum(r["record_type"] == record for r in records) == 1
    assert any(r.qs.get(group) == [identifier] for r in requests_mock.request_history)
    assert not any(r["record_type"] == record for r in resumed.read_records(MODE))


def test_permanent_denial_pauses_only_that_detail_for_four_hours(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    stream = ProjectData(client)
    requests_mock.get(URL + "project_pull_requests/list", json={"pullRequests": []})
    requests_mock.get(URL + "issues/changelog", status_code=403)
    for _ in range(3):
        list(stream.read_records(MODE))
    assert sum(r.path.endswith("issues/changelog") for r in requests_mock.request_history) == 3
    requests_mock.reset_mock()
    requests_mock.get(URL + "issues/changelog", json=api["issues/changelog"])
    body = api["issues/search"] | {"issues": [{"key": "other", "updateDate": "2025-01-03T14:59:00+0000"}]}
    requests_mock.get(URL + "issues/search", json=body, headers={"Date": "Fri, 03 Jan 2025 15:59:00 GMT"})
    assert sum(r["record_type"] == "issue_history" for r in stream.read_records(MODE)) == 1
    assert not any(r.qs.get("issue") == ["issue"] for r in requests_mock.request_history)
    assert not any("issues" in r.qs for r in requests_mock.request_history)
    requests_mock.get(
        URL + "issues/search", json=api["issues/search"], headers={"Date": "Fri, 03 Jan 2025 16:00:00 GMT"}
    )
    assert sum(r["record_type"] == "issue_history" for r in stream.read_records(MODE)) == 1
    assert any(r.qs.get("issues") == ["issue"] for r in requests_mock.request_history)


@pytest.mark.parametrize("path", ["qualityprofiles/changelog", "rules/search?activation=true"])
@pytest.mark.parametrize("status", [403, 404])
def test_incomplete_profile_preserves_the_last_complete_changelog_boundary(
    client: Client, api: dict[str, Object], requests_mock: Mocker, path: str, status: int
) -> None:
    stream = Catalogue(client)
    list(stream.read_records(MODE))
    previous = stream.state
    requests_mock.get(URL + "metrics/search", json=api["metrics/search"], headers={"Date": LATER})
    requests_mock.get(URL + path, status_code=status)
    assert any(r["record_type"] == "unavailable" for r in list(stream.read_records(MODE)))
    assert stream.state == previous
    requests_mock.get(URL + path, json=api["rules/active" if path.startswith("rules") else path])
    requests_mock.reset_mock()
    assert any(r["record_type"] == "profile_change" for r in list(stream.read_records(MODE)))
    request = next(r for r in requests_mock.request_history if r.path.endswith("qualityprofiles/changelog"))
    assert request.qs["since"] == ["2025-01-03t12:00:00+0000"]
    assert datetime.fromisoformat(stream.state["last_read"]).day == 4
