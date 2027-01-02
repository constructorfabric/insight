import json

import pytest
from airbyte_cdk.models import SyncMode
from conftest import URL
from requests_mock import Mocker
from source_sonarqube.api import Client, Object, Paging
from source_sonarqube.snapshots import FailedAnalysis, snapshots
from source_sonarqube.source import Snapshots


def test_ranges_keep_one_blame_record_no_code_and_distinct_coverage(
    client: Client, api: dict[str, Object], monkeypatch: pytest.MonkeyPatch, requests_mock: Mocker
) -> None:
    monkeypatch.setattr("source_sonarqube.snapshots.RANGE", 2)
    stream = Snapshots(client)
    records = list(stream.read_records(SyncMode.incremental))
    lines = [json.loads(r["metadata"]) for r in records if r["record_type"] == "coverage"]
    assert [line.get("lineHits") for line in lines] == [None, 0, 1]
    assert "private-source" not in str(records)
    assert lines[2]["coveredConditions"] == 1 and lines[2]["conditions"] == 2
    blame = [json.loads(r["metadata"])["scm"] for r in records if r["record_type"] == "blame"]
    assert len(blame) == 1 and [c[0] for c in blame[0]] == [1, 2, 3]
    assert lines[0]["scmRevision"] == "older" and records[0]["revision"] == "same"
    assert [json.loads(r["metadata"]) for r in records if r["record_type"] == "duplication"] == [
        api["duplications/show"]
    ]
    assert all("quality_profiles" not in r.query for r in requests_mock.request_history if "component_tree" in r.path)
    assert records[-1]["record_type"] == "complete"
    resumed = Snapshots(client)
    resumed.state = stream.state
    assert not list(resumed.read_records(SyncMode.incremental))


def test_complete_marker_uses_the_buffered_analysis_date(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    date = "2026-01-01T10:00:00+0200"
    page = api["project_analyses/search"]
    dated = page | {"analyses": [{"key": "b", "revision": "same", "date": date}]}
    requests_mock.get(URL + "project_analyses/search", [{"json": dated}, {"json": page}])

    *rows, marker = snapshots(client, {})
    assert marker["record_type"] == "complete"
    assert json.loads(marker["metadata"]) == {"records": len(rows), "date": date}


def test_changed_analysis_discards_every_file_and_preserves_checkpoint(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    page = api["project_analyses/search"]
    requests_mock.get(
        URL + "project_analyses/search", [{"json": page}, {"json": page | {"analyses": page["analyses"][1:]}}]
    )
    state = {'["sample", "main"]': "prior"}
    records = list(snapshots(client, state))
    assert [r["record_type"] for r in records] == ["incomplete"]
    assert set(state.values()) == {"prior"}


def assert_file_failure(client: Client, state: dict[str, str], reason: str) -> None:
    failed = {}
    (record,) = snapshots(client, state, failed)
    assert record["record_type"] == "incomplete"
    assert record["analysis_id"] == "b"
    assert json.loads(record["metadata"]) == {"reason": reason, "file_key": "file"}
    assert failed == {'["sample", "main"]': FailedAnalysis(analysis_id="b", count=1)}


def test_missing_blame_range_cannot_complete_snapshot(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    requests_mock.get(URL + "sources/scm", json=api["sources/scm-next"])
    state = {}
    assert_file_failure(client, state, "Line coverage and blame ranges must be contiguous")
    assert not state


def test_denied_file_waits_for_the_next_analysis_after_inventory(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    requests_mock.get(URL + "sources/lines?from=1", [{"status_code": 403}, {"json": api["sources/lines"]}])
    state = {}
    denied = list(snapshots(client, state))
    assert [r["record_type"] for r in denied] == ["unavailable", "measure", "component", "component", "measure"]
    assert all(not r["analysis_id"] for r in denied)
    assert set(state.values()) == {"b"}
    assert not list(snapshots(client, state))
    requests_mock.get(URL + "project_analyses/search", json={"analyses": [{"key": "c"}]})
    assert list(snapshots(client, state))[-1]["record_type"] == "complete"
    assert set(state.values()) == {"c"}


def test_short_file_cannot_complete_snapshot(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    requests_mock.get(URL + "sources/lines?from=3", json=api["sources/empty"])
    state = {}
    assert_file_failure(client, state, "Incomplete file coverage")
    assert not state


def test_short_test_file_does_not_advance_the_checkpoint(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    api["components/tree"]["components"][1]["qualifier"] = "UTS"
    api["measures/component_tree"]["components"] = []
    api["measures/component_tree"]["paging"]["total"] = 0
    requests_mock.get(
        URL + "measures/component?component=file&metricKeys=tests,lines,quality_profiles",
        json={"component": {"key": "file", "measures": [{"metric": "lines", "value": "3"}]}},
    )
    requests_mock.get(URL + "sources/lines?from=3", json=api["sources/empty"])
    state = {}
    assert_file_failure(client, state, "Incomplete file coverage")
    assert not state


def test_other_branches_never_use_default_branch_blame(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    branches = api["project_branches/list"]
    branches["branches"][0].update(name="feature", isMain=False)
    requests_mock.get(URL + "project_branches/list", json=branches)
    lines = api["sources/lines"]
    lines["sources"][0].update(scmAuthor="branch-author", scmDate="today")
    requests_mock.get(URL + "sources/lines?from=1", json=lines)
    records = list(snapshots(client, {}))
    assert not any(r.path.endswith("sources/scm") for r in requests_mock.request_history)
    blame = next(r for r in records if r["record_type"] == "blame")
    assert blame["branch"] == "feature"
    assert json.loads(blame["metadata"])["scm"][0] == [1, "branch-author", "today", "older"]
    for request in requests_mock.request_history:
        if request.path.endswith(("/project_analyses/search", "/sources/lines")):
            assert request.qs["branch"] == ["feature"]
        if request.path.endswith("/sources/lines"):
            assert request.qs["key"] == ["file"]


@pytest.mark.parametrize("path", ["components/tree", "measures/component_tree"])
def test_overlapping_pages_abort_before_delivery_and_allow_retry(
    client: Client, api: dict[str, Object], requests_mock: Mocker, path: str
) -> None:
    file = api[path]["components"][-1]
    for index in (1, 2):
        paging = Paging(pageIndex=index, pageSize=1, total=2)
        requests_mock.get(URL + f"{path}?p={index}", json={"paging": paging.model_dump(), "components": [file]})

    state = {'["sample", "main"]': "a"}
    failed = {}
    (record,) = snapshots(client, state, failed)
    assert record["record_type"] == "incomplete"
    assert record["analysis_id"] == "b"
    assert json.loads(record["metadata"]) == {"reason": f"Duplicate component in {path}"}
    assert failed == {'["sample", "main"]': FailedAnalysis(analysis_id="b", count=1)}
    assert state == {'["sample", "main"]': "a"}

    requests_mock.get(URL + path, json=api[path])
    retry = list(snapshots(client, state, failed))
    assert retry[-1]["record_type"] == "complete"
    assert json.loads(retry[-1]["metadata"])["records"] == len({row["unique_key"] for row in retry[:-1]})
    assert state == {'["sample", "main"]': "b"}
    assert not failed


def test_checkpoints_are_independent_per_project_and_branch(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    projects = api["components/search"]
    projects["components"].append({"key": "other"})
    projects["paging"]["total"] = 2
    requests_mock.get(URL + "components/search", json=projects)
    branches = [{"name": "main", "isMain": True}, {"name": "feature", "isMain": False}]
    requests_mock.get(URL + "project_branches/list", json={"branches": branches})
    state = {'["sample", "main"]': "b"}
    records = list(snapshots(client, state))
    expected = {("other", "feature"), ("other", "main"), ("sample", "feature")}
    assert {(r["project_key"], r["branch"]) for r in records if r["record_type"] == "complete"} == expected
    assert state == {json.dumps(pair): "b" for pair in expected | {("sample", "main")}}
    assert not list(snapshots(client, state))


def test_conflicting_blame_aborts_snapshot(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    binding = api["sources/scm"]
    binding["scm"][0][3] = "conflicting"
    requests_mock.get(URL + "sources/scm?from=1", json=binding)
    state = {}
    assert_file_failure(client, state, "Coverage and blame revisions differ")
    assert not state


def test_line_hits_keep_their_count(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    page = api["sources/lines"]
    page["sources"][1]["lineHits"] = 17
    requests_mock.get(URL + "sources/lines?from=1", json=page)
    lines = [json.loads(r["metadata"]) for r in snapshots(client, {}) if r["record_type"] == "coverage"]
    assert [line.get("lineHits") for line in lines] == [None, 17, 1]
