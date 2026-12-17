import json

import pytest
from airbyte_cdk.models import SyncMode
from conftest import URL
from requests_mock import Mocker
from source_sonarqube.api import Client, Object, ReadError
from source_sonarqube.snapshots import snapshots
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


def test_missing_blame_range_cannot_complete_snapshot(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    requests_mock.get(URL + "sources/scm", json=api["sources/scm-next"])
    state = {}
    with pytest.raises(ReadError, match="contiguous"):
        list(snapshots(client, state))
    assert not state


def test_denied_file_is_retried_without_advancing_state(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    requests_mock.get(URL + "sources/lines?from=1", [{"status_code": 403}, {"json": api["sources/lines"]}])
    state = {}
    denied = list(snapshots(client, state))
    assert [r["record_type"] for r in denied] == ["unavailable", "measure", "component", "component", "measure"]
    assert all(not r["analysis_id"] for r in denied)
    assert not state
    assert list(snapshots(client, state))[-1]["record_type"] == "complete"
    assert set(state.values()) == {"b"}


def test_short_file_cannot_complete_snapshot(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    requests_mock.get(URL + "sources/lines?from=3", json=api["sources/empty"])
    state = {}
    with pytest.raises(ReadError, match="Incomplete file"):
        list(snapshots(client, state))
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
    with pytest.raises(ReadError, match="Incomplete file coverage"):
        list(snapshots(client, state))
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
