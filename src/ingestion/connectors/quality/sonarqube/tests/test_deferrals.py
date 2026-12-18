import json

import pytest
from conftest import URL
from requests_mock import Mocker
from source_sonarqube.api import Client, Object, Unauthorized
from source_sonarqube.snapshots import Failures, snapshots

MAIN = json.dumps(["sample", "main"])


@pytest.mark.parametrize(
    "task", [{"branch": "feature"}, {"pullRequest": "7"}, {"branch": "main", "branchType": "PULL_REQUEST"}]
)
@pytest.mark.parametrize("queued", [True, False])
def test_unrelated_tasks_allow_a_snapshot(
    client: Client, api: dict[str, Object], requests_mock: Mocker, task: Object, queued: bool
) -> None:
    data = {"queue": [task]} if queued else {"queue": [], "current": task | {"status": "IN_PROGRESS"}}
    requests_mock.get(URL + "ce/component", json=data)
    assert list(snapshots(client, {}))[-1]["record_type"] == "complete"


def test_third_deferral_skips_only_that_analysis(
    client: Client, api: dict[str, Object], requests_mock: Mocker, caplog: pytest.LogCaptureFixture
) -> None:
    requests_mock.get(URL + "ce/component", json={"queue": [{"branch": "main"}]})
    failed: Failures = {}
    state: dict[str, str] = {}
    keys = set()
    for attempt in range(1, 4):
        caplog.clear()
        (record,) = snapshots(client, state, failed)
        keys.add(record["unique_key"])
        assert json.loads(record["metadata"])["reason"] == "analysis_in_progress"
        logs = [r for r in caplog.records if getattr(r, "project_key", None) == "sample"]
        assert [(r.branch, r.deferrals) for r in logs] == [("main", attempt)]
        assert failed[MAIN].count == 0
    assert len(keys) == 3 and not state
    assert not list(snapshots(client, state, failed))
    requests_mock.get(URL + "ce/component", json=api["ce/component"])
    requests_mock.get(URL + "project_analyses/search", json={"analyses": [{"key": "c"}]})
    assert list(snapshots(client, state, failed))[-1]["record_type"] == "complete"
    assert state == {MAIN: "c"} and not failed


@pytest.mark.parametrize("path", ["sources/lines", "sources/scm", "duplications/show"])
def test_missing_file_waits_after_inventory(
    client: Client, api: dict[str, Object], requests_mock: Mocker, path: str
) -> None:
    requests_mock.get(URL + path, status_code=404)
    state: dict[str, str] = {}
    records = list(snapshots(client, state))
    assert records[0]["record_type"] == "unavailable"
    assert any(r["record_type"] == "component" for r in records)
    assert state == {MAIN: "b"}
    assert not list(snapshots(client, state))


def test_replayed_attempts_keep_the_same_key(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    requests_mock.get(URL + "sources/lines", status_code=400)
    (first,) = snapshots(client, {})
    (again,) = snapshots(client, {})
    assert first["unique_key"] == again["unique_key"]


@pytest.mark.parametrize("listing", [True, False])
def test_snapshot_authentication_stops_at_listing_or_recheck(
    client: Client, api: dict[str, Object], requests_mock: Mocker, listing: bool
) -> None:
    if listing:
        requests_mock.get(URL + "project_branches/list", status_code=401)
    else:
        requests_mock.get(
            URL + "project_analyses/search", [{"json": api["project_analyses/search"]}, {"status_code": 401}]
        )
        requests_mock.get(URL + "sources/lines", status_code=400)
    with pytest.raises(Unauthorized):
        list(snapshots(client, {}))


@pytest.mark.parametrize(("status", "kind"), [(400, "incomplete"), (403, "unavailable")])
def test_failed_recheck_preserves_the_failure_count(
    client: Client, api: dict[str, Object], requests_mock: Mocker, status: int, kind: str
) -> None:
    requests_mock.get(
        URL + "project_analyses/search", [{"json": api["project_analyses/search"]}, {"status_code": status}]
    )
    requests_mock.get(URL + "sources/lines", status_code=400)
    failed: Failures = {}
    (record,) = snapshots(client, {}, failed)
    assert record["record_type"] == kind
    assert "project_analyses/search" in record["metadata"]
    assert not failed


@pytest.mark.parametrize(("status", "found", "counted"), [(400, True, False), (503, False, False), (503, True, True)])
def test_initial_analysis_error_counts_only_confirmed_transient_failures(
    client: Client,
    api: dict[str, Object],
    requests_mock: Mocker,
    monkeypatch: pytest.MonkeyPatch,
    status: int,
    found: bool,
    counted: bool,
) -> None:
    monkeypatch.setattr("source_sonarqube.api.sleep", lambda _: None)
    current = api["project_analyses/search"] if found else {"analyses": []}
    errors = [{"status_code": status}] * (3 if status == 503 else 1)
    requests_mock.get(URL + "project_analyses/search", [*errors, {"json": current}])
    failed: Failures = {}
    (record,) = snapshots(client, {}, failed)
    assert record["record_type"] == "incomplete"
    assert record["analysis_id"] == ("b" if counted else "")
    assert bool(failed) == counted
