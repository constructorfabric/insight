import json
from itertools import islice

import pytest
from conftest import URL
from requests_mock import Mocker
from source_sonarqube.api import Client, Object
from source_sonarqube.snapshots import FailedAnalysis, snapshots


def test_replay_after_interrupted_delivery(client: Client, api: dict[str, Object]) -> None:
    state: dict[str, str] = {}
    stream = snapshots(client, state)
    delivered = list(islice(stream, 3))
    stream.close()
    assert len(delivered) == 3
    assert not state
    retry = list(snapshots(client, state))
    assert retry[:3] == delivered
    assert retry[-1]["record_type"] == "complete"
    assert len({r["unique_key"] for r in delivered + retry}) == len(retry)
    assert json.loads(retry[-1]["metadata"])["records"] == len(retry) - 1
    assert not list(snapshots(client, state))


def test_new_analysis_of_same_commit_keeps_both_sets_of_lines(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    page = api["project_analyses/search"]
    first = page | {"analyses": page["analyses"][1:]}
    requests_mock.get(URL + "project_analyses/search", json=first)
    state: dict[str, str] = {}
    previous = list(snapshots(client, state))
    requests_mock.get(URL + "project_analyses/search", json=page)
    current = list(snapshots(client, state))
    lines = [r for r in previous + current if r["record_type"] == "coverage"]
    assert {r["revision"] for r in lines} == {"same"}
    assert {(r["analysis_id"], r["line_number"]) for r in lines} == {
        (analysis, line) for analysis in ("a", "b") for line in (1, 2, 3)
    }
    assert len({r["unique_key"] for r in lines}) == len(lines) == 6
    assert list(state.values()) == ["b"]


@pytest.mark.parametrize("vanished", [False, True])
def test_change_during_read_retries_latest_without_relabelling_lines(
    client: Client, api: dict[str, Object], requests_mock: Mocker, vanished: bool
) -> None:
    page = api["project_analyses/search"]
    latest = {"analyses": [{"key": "c", "revision": "same"}]}
    requests_mock.get(
        URL + "project_analyses/search",
        [{"json": page}, {"json": {"analyses": []} if vanished else latest}, {"json": latest}],
    )
    partition = json.dumps(["sample", "main"])
    saved = {partition: "a"}
    state = saved.copy()
    interrupted = list(snapshots(client, state))
    assert [(r["analysis_id"], r["record_type"]) for r in interrupted] == [("b", "incomplete")]
    assert state == saved
    restored = list(snapshots(client, state))
    assert {r["analysis_id"] for r in restored} == {"c"}
    assert restored[-1]["record_type"] == "complete"
    assert state == {partition: "c"}
    assert not list(snapshots(client, state))


def test_spool_overflow_keeps_the_previous_analysis(
    client: Client, api: dict[str, Object], monkeypatch: pytest.MonkeyPatch
) -> None:
    saved = {json.dumps(["sample", "main"]): "a"}
    state = saved.copy()
    failed = {}
    with monkeypatch.context() as patch:
        patch.setattr("source_sonarqube.snapshots.MAX_SNAPSHOT_BYTES", 1)
        (record,) = snapshots(client, state, failed)
    assert record["record_type"] == "incomplete"
    assert record["analysis_id"] == "b"
    assert json.loads(record["metadata"]) == {"reason": "Snapshot exceeds temporary storage limit"}
    assert failed == {json.dumps(["sample", "main"]): FailedAnalysis(analysis_id="b", count=1)}
    assert state == saved
    retry = list(snapshots(client, state, failed))
    assert retry[-1]["analysis_id"] == "b"
    assert retry[-1]["record_type"] == "complete"
    assert not failed
