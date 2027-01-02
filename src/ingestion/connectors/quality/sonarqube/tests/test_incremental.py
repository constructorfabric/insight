import json
import logging

import pytest
from airbyte_cdk.models import ConfiguredAirbyteCatalog, ConfiguredAirbyteStream, DestinationSyncMode, SyncMode, Type
from conftest import URL
from requests_mock import Mocker
from source_sonarqube.api import Client, Object
from source_sonarqube.source import SonarQube

DATE = "Fri, 03 Jan 2025 12:00:00 GMT"
MODE = SyncMode.incremental


def test_overlap_suppresses_unchanged_details_and_keeps_boundary_changes(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    stream = SonarQube().streams(client.config.model_dump())[0]
    first = list(stream.read_records(MODE))
    assert any(r["record_type"] == "issue_history" for r in first)
    saved = stream.state
    requests_mock.reset_mock()
    again = list(stream.read_records(MODE))
    paths = [r.path.split("/api/")[1] for r in requests_mock.request_history]
    assert not {
        "issues/changelog",
        "hotspots/show",
        "qualitygates/project_status",
        "components/tree",
        "measures/component",
        "measures/search_history",
    }.intersection(paths)
    assert not {"analysis", "metric_history", "issue", "hotspot", "task", "task_history"}.intersection(
        r["record_type"] for r in again
    )
    for r in requests_mock.request_history:
        if r.path.endswith("issues/search"):
            assert r.qs["s"] == ["update_date"] and r.qs["asc"] == ["false"]
        if r.path.endswith(("project_analyses/search", "measures/search_history")):
            assert r.qs["from"] == ["2025-01-03t00:00:00+0000"]
        if r.path.endswith("ce/activity"):
            assert r.qs["minsubmittedat"] == ["2025-01-03t10:00:00+0000"]
    for group in ("issues", "hotspots"):
        page = api[group + "/search"]
        item = page[group][0] | {"updateDate": "2025-01-03T11:00:01+0000"}
        requests_mock.get(URL + group + "/search?branch=main", json=page | {group: [item]}, headers={"Date": DATE})
    stream.state = saved
    changed = list(stream.read_records(MODE))
    for kind in ("issue", "hotspot", "issue_history", "hotspot_review"):
        assert [r["branch"] for r in changed if r["record_type"] == kind] == ["main"], kind


def test_issue_floor_stops_paging_and_hotspots_filter_unsorted_rows(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    stream = SonarQube().streams(client.config.model_dump())[0]
    list(stream.read_records(MODE))
    old = {"key": "old", "updateDate": "2025-01-03T10:59:59+0000"}
    new = {"key": "new", "updateDate": "2025-01-03T11:00:00+0000"}
    page = {"paging": {"total": 10001, "pageIndex": 1, "pageSize": 100}, "issues": [new, old]}
    requests_mock.get(URL + "issues/search", json=page, headers={"Date": DATE})
    h = {"paging": {"total": 2, "pageIndex": 1, "pageSize": 100}, "hotspots": [old, new]}
    requests_mock.get(URL + "hotspots/search", json=h)
    records = list(stream.read_records(MODE))
    for kind in ("issue", "hotspot"):
        assert [json.loads(r["metadata"])["key"] for r in records if r["record_type"] == kind] == ["new", "new"]


def test_catalogue_waits_a_server_day_and_resumes_profile_changes(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    stream = SonarQube().streams(client.config.model_dump())[2]
    assert list(stream.read_records(MODE))
    assert not any(r.path.endswith("rules/show") for r in requests_mock.request_history)
    requests_mock.reset_mock()
    assert not list(stream.read_records(MODE))
    assert requests_mock.call_count == 1
    requests_mock.get(
        URL + "metrics/search", json=api["metrics/search"], headers={"Date": "Sat, 04 Jan 2025 12:00:00 GMT"}
    )
    assert list(stream.read_records(MODE))
    request = next(r for r in requests_mock.request_history if r.path.endswith("qualityprofiles/changelog"))
    assert request.qs["since"] == ["2025-01-03t12:00:00+0000"]


@pytest.mark.parametrize("path", ["issues/search", "project_branches/list"])
def test_failed_project_keeps_its_cursor_and_later_project_checkpoints(
    client: Client, api: dict[str, Object], requests_mock: Mocker, path: str
) -> None:
    for index, project in enumerate(("sample", "other"), 1):
        requests_mock.get(
            URL + f"components/search?p={index}",
            json={"paging": {"total": 2, "pageSize": 1, "pageIndex": index}, "components": [{"key": project}]},
        )
    param = "components" if path == "issues/search" else "project"
    requests_mock.get(URL + path + "?" + param + "=sample", status_code=400)
    source = SonarQube()
    config = client.config.model_dump() | {"sonarqube_token": "example"}
    logger = logging.getLogger(__name__)
    stream = source.discover(logger, config).streams[0]
    configured = ConfiguredAirbyteStream(
        stream=stream,
        sync_mode=MODE,
        destination_sync_mode=DestinationSyncMode.append_dedup,
        cursor_field=stream.default_cursor_field,
    )
    messages = list(source.read(logger, config, ConfiguredAirbyteCatalog(streams=[configured]), []))
    records = [m.record.data for m in messages if m.type == Type.RECORD]
    assert any(r["project_key"] == "sample" and "HTTP 400" in r["metadata"] for r in records)
    assert any(r["project_key"] == "other" and r["record_type"] == "analysis" for r in records)
    states = [vars(m.state.stream.stream_state)["projects"] for m in messages if m.type == Type.STATE]
    assert set(states[0]) == {"sample"}
    failures = states[-1]["sample"]["failures"]
    assert {k: v["count"] for k, v in failures.items()} == (
        {"branches": 1} if path == "project_branches/list" else {"branch:main": 1, "pull:7": 1}
    )
    assert "branch:main" not in states[-1]["sample"]["scopes"]
    assert [set(state["other"]["scopes"]) for state in states if "other" in state] == [
        set(),
        {"branch:main"},
        {"branch:main", "pull:7"},
    ]
    order = [r.path.split("/api/")[1] for r in requests_mock.request_history]
    assert order.index("components/show") > max(i for i, p in enumerate(order) if p == "components/search")


def test_abandoned_reads_leave_no_cursor(client: Client, api: dict[str, Object]) -> None:
    projects, _, catalogue = SonarQube().streams(client.config.model_dump())
    for stream in (projects, catalogue):
        saved = stream.state
        read = stream.read_records(MODE)
        next(read)
        read.close()
        assert stream.state == saved and not any(stream.state.values())


def test_new_ids_at_the_same_time_and_new_points_advance_only_after_delivery(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    stream = SonarQube().streams(client.config.model_dump())[0]
    list(stream.read_records(MODE))
    saved = stream.state
    for path, field, id_field in (("ce/activity", "tasks", "id"), ("project_analyses/search", "analyses", "key")):
        page = api[path]
        head = page[field][0]
        values = [head, head | {id_field: "new"}]
        if field == "analyses":
            values.append(head | {"key": "next", "date": "2025-01-04"})
        requests_mock.get(URL + path, json=page | {field: values, "paging": page["paging"] | {"total": len(values)}})
    history = api["measures/search_history"]
    series = history["measures"][0]
    requests_mock.get(
        URL + "measures/search_history",
        json=history | {"measures": [series | {"history": [*series["history"], {"date": "2025-01-04"}]}]},
    )
    requests_mock.get(URL + "issues/search?pullRequest=7", status_code=400)
    records = list(stream.read_records(MODE))
    assert records[-1]["record_type"] == "incomplete"
    assert stream.state["projects"]["sample"]["scopes"]["pull:7"] == saved["projects"]["sample"]["scopes"]["pull:7"]
    for kind, expected in (("task", 1), ("analysis", 2), ("gate_result", 2), ("metric_history", 1)):
        assert sum(r["record_type"] == kind for r in records) == expected, kind
    assert [r.qs["analysisid"] for r in requests_mock.request_history if "analysisid" in r.qs][-2:] == [
        ["new"],
        ["next"],
    ]
    requests_mock.get(URL + "issues/search", json=api["issues/search"], headers={"Date": DATE})
    requests_mock.reset_mock()
    records = list(stream.read_records(MODE))
    for kind in ("task", "analysis", "gate_result", "metric_history"):
        assert sum(r["record_type"] == kind for r in records) == 0, kind
    assert [r.qs["analysisid"] for r in requests_mock.request_history if "analysisid" in r.qs] == []
    assert not any(
        r["record_type"] in {"task", "analysis", "gate_result", "metric_history"} for r in stream.read_records(MODE)
    )


def test_empty_project_listing_removes_project_cursors(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    source = SonarQube()
    config = client.config.model_dump() | {"sonarqube_token": "example"}
    logger = logging.getLogger(__name__)
    stream = source.discover(logger, config).streams[0]
    configured = ConfiguredAirbyteStream(
        stream=stream,
        sync_mode=MODE,
        destination_sync_mode=DestinationSyncMode.append_dedup,
        cursor_field=stream.default_cursor_field,
    )
    catalog = ConfiguredAirbyteCatalog(streams=[configured])
    saved = [m.state for m in source.read(logger, config, catalog, []) if m.type == Type.STATE]
    requests_mock.get(
        URL + "components/search", json={"paging": {"pageIndex": 1, "pageSize": 100, "total": 0}, "components": []}
    )
    states = [
        vars(m.state.stream.stream_state) for m in source.read(logger, config, catalog, saved) if m.type == Type.STATE
    ]
    assert states == [{"projects": {}}]
