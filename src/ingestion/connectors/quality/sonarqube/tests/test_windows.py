import json
import logging
from datetime import UTC, datetime

import pytest
from airbyte_cdk.models import SyncMode
from conftest import URL
from requests_mock import Mocker
from source_sonarqube.api import Client, Object, ReadError, Unauthorized
from source_sonarqube.catalogue import catalogue
from source_sonarqube.projects import project_list, search
from source_sonarqube.records import Scope
from source_sonarqube.source import Catalogue, ProjectData

MODE = SyncMode.incremental
DATE = "Fri, 03 Jan 2025 13:00:00 GMT"
LATE = "2025-01-03T10:30:00+0000"


def page(field: str, items: list[Object], total: int | None = None, index: int = 1, size: int = 100) -> Object:
    return {
        "paging": {"total": len(items) if total is None else total, "pageSize": size, "pageIndex": index},
        field: items,
    }


def test_new_analysis_widens_both_finding_windows(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    stream = ProjectData(client)
    list(stream.read_records(MODE))
    analyses = [{"key": "d", "date": "2025-01-03T12:15:00+0000"}, {"key": "c", "date": LATE}]
    requests_mock.get(URL + "project_analyses/search", json=page("analyses", analyses))
    requests_mock.get(URL + "project_pull_requests/list", json={"pullRequests": [{"key": "7", "analysisDate": LATE}]})
    for group in ("issues", "hotspots"):
        requests_mock.get(
            URL + group + "/search", json=page(group, [{"key": "late", "updateDate": LATE}]), headers={"Date": DATE}
        )
    records = list(stream.read_records(MODE))
    for kind in ("issue", "hotspot"):
        assert [r["pull_request"] for r in records if r["record_type"] == kind] == ["", "7"], kind
    assert not any(r["record_type"] in {"issue", "hotspot"} for r in stream.read_records(MODE))


def test_all_metric_batches_stop_at_the_same_analysis(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    stream = ProjectData(client)
    metrics = [{"key": f"m{i}"} for i in range(16)]
    requests_mock.get(URL + "metrics/search", json=page("metrics", metrics), headers={"Date": DATE})
    points = [{"date": "2025-01-03T00:00:00+0000"}, {"date": LATE}]
    for batch in (metrics[:15], metrics[15:]):
        names = ",".join(m["key"] for m in batch)
        data = page("measures", [{"metric": batch[0]["key"], "history": points}])
        requests_mock.get(URL + "measures/search_history?metrics=" + names, json=data)
    records = list(stream.read_records(MODE))
    assert {json.loads(r["metadata"])["metric"] for r in records if r["record_type"] == "metric_history"} == {
        "m0",
        "m15",
    }
    assert [json.loads(r["metadata"])["point"]["date"] for r in records if r["record_type"] == "metric_history"] == [
        points[0]["date"]
    ] * 2
    calls = [r.qs["to"] for r in requests_mock.request_history if r.path.endswith("search_history")]
    assert calls == [["2025-01-03t00:00:00+0000"]] * 2
    requests_mock.reset_mock()
    list(stream.read_records(MODE))
    assert not any(r.path.endswith("search_history") for r in requests_mock.request_history)
    requests_mock.get(URL + "project_analyses/search", json=page("analyses", [{"key": "late", "date": LATE}]))
    assert sum(r["record_type"] == "metric_history" for r in stream.read_records(MODE)) == 2


def test_out_of_order_task_is_read_once(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    stream = ProjectData(client)
    list(stream.read_records(MODE))
    late = {"id": "late", "submittedAt": LATE}
    requests_mock.get(URL + "ce/activity", json=page("tasks", [api["ce/activity"]["tasks"][0], late]))
    for expected in (["late"], []):
        tasks = [json.loads(r["metadata"])["id"] for r in stream.read_records(MODE) if r["record_type"] == "task"]
        assert tasks == expected


def test_task_limit_preserves_project_history(
    caplog: pytest.LogCaptureFixture,
    client: Client,
    api: dict[str, Object],
    requests_mock: Mocker,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr("source_sonarqube.projects.SEARCH_LIMIT", 2)
    tasks = api["ce/activity"]["tasks"]
    requests_mock.get(URL + "ce/activity", json=page("tasks", tasks, 3, size=2))
    records = list(ProjectData(client).read_records(MODE))
    assert any(r["record_type"] == "analysis" for r in records)
    assert any(r["record_type"] == "task_history" and json.loads(r["metadata"]).get("truncated") for r in records)
    assert len([r for r in requests_mock.request_history if r.path.endswith("ce/activity")]) == 1
    assert len([r for r in caplog.records if "sample" in r.message and "truncated" in r.message]) == 1


def test_first_issue_read_tolerates_shifted_pages(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    item = api["issues/search"]["issues"][0]
    requests_mock.get(
        URL + "issues/search?p=1",
        [
            {"json": page("issues", [item], 2, 1, 1), "headers": {"Date": DATE}},
            {"json": page("issues", [item]), "headers": {"Date": DATE}},
        ],
    )
    requests_mock.get(URL + "issues/search?p=2", json=page("issues", [item], 2, 2, 1), headers={"Date": DATE})
    stream = ProjectData(client)
    records = list(stream.read_records(MODE))
    assert sum(r["record_type"] == "issue" for r in records) == 2
    assert "branch:main" in stream.state["projects"]["sample"]["scopes"]


def test_failed_scopes_leave_project_details_active(
    client: Client, api: dict[str, Object], requests_mock: Mocker, caplog: pytest.LogCaptureFixture
) -> None:
    stream = ProjectData(client)
    requests_mock.get(URL + "issues/changelog?issue=issue", status_code=400)
    keys = set()
    for _ in range(3):
        errors = [r for r in stream.read_records(MODE) if r["record_type"] == "incomplete"]
        assert [(r["branch"], r["pull_request"]) for r in errors] == [("main", ""), ("", "7")]
        keys.update(r["unique_key"] for r in errors)
    assert len(keys) == 6
    caplog.clear()
    with caplog.at_level(logging.WARNING):
        assert "project_details" in {r["record_type"] for r in stream.read_records(MODE)}
    assert len([r for r in caplog.records if "sample" in r.message and "HTTP 400" in r.message]) == 2
    requests_mock.get(
        URL + "components/search", json=api["components/search"], headers={"Date": "Sun, 05 Jan 2025 13:00:00 GMT"}
    )
    requests_mock.get(URL + "issues/changelog", json=api["issues/changelog"])
    assert any(r["record_type"] == "issue_history" for r in list(stream.read_records(MODE)))
    assert not stream.state["projects"]["sample"]["failures"]


@pytest.mark.parametrize("path", ["components/show", "issues/changelog"])
def test_project_authentication_errors_stop_the_stream(
    client: Client, api: dict[str, Object], requests_mock: Mocker, path: str
) -> None:
    requests_mock.get(URL + path, status_code=401)
    with pytest.raises(Unauthorized):
        list(ProjectData(client).read_records(MODE))


def test_denied_search_keeps_start_and_fingerprints(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    stream = ProjectData(client)
    list(stream.read_records(MODE))
    old = stream.state["projects"]["sample"]["scopes"]
    requests_mock.get(URL + "issues/search", json=page("issues", []), headers={"Date": DATE})
    requests_mock.get(URL + "hotspots/search", status_code=403)
    list(stream.read_records(MODE))
    assert stream.state["projects"]["sample"]["scopes"] == old


@pytest.mark.parametrize("catalogue_read", [True, False])
def test_server_time_is_mandatory(
    client: Client, api: dict[str, Object], requests_mock: Mocker, catalogue_read: bool
) -> None:
    for path in ("metrics/search", "issues/search", "hotspots/search", "issues/changelog", "hotspots/show"):
        requests_mock.get(URL + path, json=api[path])
    if catalogue_read:
        with pytest.raises(ReadError, match="server date"):
            list(Catalogue(client).read_records(MODE))
    else:
        assert any("server date" in r["metadata"] for r in ProjectData(client).read_records(MODE))


def test_issue_window_switches_to_index_after_limit(
    client: Client, requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr("source_sonarqube.projects.SEARCH_LIMIT", 1)
    items = [{"key": k, "updateDate": LATE} for k in ("a", "b")]
    requests_mock.get(URL + "issues/search", json=page("issues", items[:1], 2, size=1))
    requests_mock.get(URL + "issues/list", json={"issues": items})
    requests_mock.get(URL + "issues/search?issues=a,b", json=page("issues", items))
    assert {i["key"] for i in search(Scope(client, "p"), "issues", datetime(2025, 1, 1, tzinfo=UTC))} == {"a", "b"}


@pytest.mark.parametrize("truncated", [True, False])
def test_rule_catalogue_splits_by_repository(
    truncated: bool, client: Client, api: dict[str, Object], requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr("source_sonarqube.catalogue.SEARCH_LIMIT", 1)
    data = page("rules", [], 2)
    data["facets"] = [{"property": "repositories", "values": [{"val": v, "count": 1} for v in ("a", "b")]}]
    if truncated:
        data["facets"] = []
        requests_mock.get(URL + "rules/repositories", json={"repositories": [{"key": "a"}, {"key": "b"}]})
    requests_mock.get(URL + "rules/search", json=data)
    requests_mock.get(URL + "rules/search?activation=true", json=api["rules/active"])
    for repo in ("a", "b"):
        requests_mock.get(URL + "rules/search?repositories=" + repo, json=page("rules", [{"key": repo}]))
    assert [json.loads(r["metadata"])["catalog"]["key"] for r in catalogue(client) if r["record_type"] == "rule"] == [
        "a",
        "b",
    ]


def test_project_search_names_its_window(client: Client, requests_mock: Mocker) -> None:
    requests_mock.get(URL + "components/search", json=page("components", [], 10001))
    with pytest.raises(ReadError, match="10,000"):
        project_list(client)


def test_denied_search_retries_the_lower_analysis_floor(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    stream = ProjectData(client)
    list(stream.read_records(MODE))
    requests_mock.get(URL + "project_analyses/search", json=page("analyses", [{"key": "late", "date": LATE}]))
    requests_mock.get(URL + "issues/search", status_code=403)
    list(stream.read_records(MODE))
    requests_mock.get(
        URL + "issues/search", json=page("issues", [{"key": "late", "updateDate": LATE}]), headers={"Date": DATE}
    )
    assert [r["branch"] for r in stream.read_records(MODE) if r["record_type"] == "issue"] == ["main"]


def test_denied_listing_preserves_scope_cursors(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    stream = ProjectData(client)
    list(stream.read_records(MODE))
    old = stream.state["projects"]["sample"]["scopes"]
    for path in ("project_branches/list", "project_pull_requests/list"):
        requests_mock.get(URL + path, status_code=403)
    list(stream.read_records(MODE))
    for name, cursor in old.items():
        assert stream.state["projects"]["sample"]["scopes"][name] == cursor


def test_finished_task_supersedes_the_queue_copy(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    task = api["ce/activity"]["tasks"][0]
    requests_mock.get(URL + "ce/component", json={"queue": [task | {"status": "IN_PROGRESS"}]})
    requests_mock.get(URL + "ce/activity", json=page("tasks", [task | {"status": "SUCCESS"}]))
    tasks = [
        json.loads(r["metadata"])["status"]
        for r in ProjectData(client).read_records(MODE)
        if r["record_type"] == "task"
    ]
    assert tasks == ["SUCCESS"]


def test_duplicate_rules_do_not_advance_the_catalogue(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    requests_mock.get(URL + "rules/search", json=page("rules", [{"key": "same"}] * 2))
    requests_mock.get(URL + "rules/search?activation=true", json=api["rules/active"])
    stream = Catalogue(client)
    with pytest.raises(ReadError, match="Incomplete results for rules/search"):
        list(stream.read_records(MODE))
    assert stream.state["last_read"] is None


@pytest.mark.parametrize(
    ("path", "scope", "healthy"),
    [
        ("components/show", "project", "branch"),
        ("issues/search?branch=main", "branch:main", "pull_request"),
        ("issues/search?pullRequest=7", "pull:7", "branch"),
    ],
)
def test_pause_is_local_and_expires_after_four_hours(
    client: Client,
    api: dict[str, Object],
    requests_mock: Mocker,
    caplog: pytest.LogCaptureFixture,
    path: str,
    scope: str,
    healthy: str,
) -> None:
    stream = ProjectData(client)
    bad = requests_mock.get(URL + path, status_code=400)
    for _ in range(3):
        list(stream.read_records(MODE))
    for hour in ("12", "15"):
        caplog.clear()
        requests_mock.get(
            URL + "components/search",
            json=api["components/search"],
            headers={"Date": f"Fri, 03 Jan 2025 {hour}:59:59 GMT"},
        )
        records = list(stream.read_records(MODE))
        assert any(r["record_type"] == healthy for r in records)
        assert bad.call_count == 3
        assert (
            len([r for r in caplog.records if scope in r.message and "sample" in r.message and "HTTP 400" in r.message])
            == 1
        )
    requests_mock.get(
        URL + "components/search", json=api["components/search"], headers={"Date": "Fri, 03 Jan 2025 16:00:00 GMT"}
    )
    list(stream.read_records(MODE))
    assert bad.call_count == 4
    assert stream.state["projects"]["sample"]["failures"][scope]["count"] == 1


def test_success_breaks_a_scope_failure_streak(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    stream = ProjectData(client)
    path = URL + "components/show"
    requests_mock.get(
        path, [{"status_code": 400}, {"status_code": 400}, {"json": api["components/show"]}, {"status_code": 400}]
    )
    for _ in range(4):
        list(stream.read_records(MODE))
    assert stream.state["projects"]["sample"]["failures"]["project"]["count"] == 1
