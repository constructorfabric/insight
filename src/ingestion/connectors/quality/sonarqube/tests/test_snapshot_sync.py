import json
import logging
import tempfile
from collections.abc import Iterator

import pytest
import requests
from airbyte_cdk.logger import AirbyteLogFormatter
from airbyte_cdk.models import (
    AirbyteMessage,
    AirbyteStateMessage,
    AirbyteStream,
    ConfiguredAirbyteCatalog,
    ConfiguredAirbyteStream,
    DestinationSyncMode,
    SyncMode,
    Type,
)
from airbyte_cdk.sources.connector_state_manager import ConnectorStateManager
from airbyte_cdk.utils.traced_exception import AirbyteTracedException
from conftest import URL
from requests_mock import Mocker
from source_sonarqube.api import Client, Object, ReadError
from source_sonarqube.source import Snapshots, SonarQube

MAIN = json.dumps(["sample", "main"])
OTHER = json.dumps(["other", ""])
FIRST_FAILURE = {MAIN: {"analysis_id": "b", "count": 1}}


def sync(client: Client, state: AirbyteStateMessage | None = None) -> Iterator[AirbyteMessage]:
    config = client.config.model_dump() | {"sonarqube_token": "example"}
    stream = AirbyteStream(name="file_snapshots", json_schema={}, supported_sync_modes=[SyncMode.incremental])
    configured = ConfiguredAirbyteStream(
        stream=stream,
        sync_mode=SyncMode.incremental,
        destination_sync_mode=DestinationSyncMode.append_dedup,
        cursor_field=["analysis_id"],
    )
    catalog = ConfiguredAirbyteCatalog(streams=[configured])
    for message in SonarQube().read(logging.getLogger(__name__), config, catalog, [state] if state else []):
        if message.type in {Type.STATE, Type.RECORD}:
            yield message


def checkpoint(message: AirbyteMessage) -> dict[str, object]:
    assert message.type == Type.STATE
    return vars(message.state.stream.stream_state)


@pytest.fixture
def two_projects(api: dict[str, Object], requests_mock: Mocker) -> None:
    projects = api["components/search"]
    projects["components"].append({"key": "other"})
    projects["paging"]["total"] = 2
    requests_mock.get(URL + "components/search", json=projects)
    requests_mock.get(URL + "project_branches/list?project=other", status_code=404)


@pytest.fixture
def short_file(api: dict[str, Object], requests_mock: Mocker) -> None:
    requests_mock.get(URL + "sources/lines?branch=main&from=3", json=api["sources/empty"])


@pytest.mark.usefixtures("two_projects", "short_file")
def test_bad_file_and_later_project_each_get_a_checkpoint(client: Client, requests_mock: Mocker) -> None:
    manager = ConnectorStateManager()
    manager.update_state_for_stream("file_snapshots", None, {"last_analysis": {MAIN: "a"}})
    legacy = manager.create_state_message("file_snapshots", None)
    error, first, *records, second = sync(client, legacy.state)

    assert error.record.data["record_type"] == "incomplete"
    assert error.record.data["analysis_id"] == "b"
    assert error.record.data["project_key"] == "sample"
    assert json.loads(error.record.data["metadata"]) == {"reason": "Incomplete file coverage", "file_key": "file"}
    assert checkpoint(first) == {"last_analysis": {MAIN: "a"}, "failed_analysis": FIRST_FAILURE}
    assert all(m.record.data["project_key"] == "other" and m.record.data["branch"] == "" for m in records)
    assert records[-1].record.data["record_type"] == "complete"
    assert checkpoint(second) == {"last_analysis": {MAIN: "a", OTHER: "b"}, "failed_analysis": FIRST_FAILURE}
    assert sum(r.path.endswith("/metrics/search") for r in requests_mock.request_history) == 1
    assert any(r.path.endswith("/sources/scm") and r.qs["from"] == ["3"] for r in requests_mock.request_history)


def test_partition_error_does_not_skip_another_branch(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    branches = api["project_branches/list"]
    branches["branches"].append({"name": "feature", "isMain": False})
    requests_mock.get(URL + "project_branches/list", json=branches)
    tree = api["components/tree"]
    requests_mock.get(URL + "components/tree?branch=main", json=tree | {"components": tree["components"][:1]})
    error, first, *records, second = sync(client)

    assert error.record.data["record_type"] == "incomplete"
    assert json.loads(error.record.data["metadata"]) == {"reason": "Incomplete results for components/tree"}
    assert checkpoint(first) == {"last_analysis": {}, "failed_analysis": FIRST_FAILURE}
    assert all(m.record.data["branch"] == "feature" for m in records)
    assert records[-1].record.data["record_type"] == "complete"
    feature = json.dumps(["sample", "feature"])
    assert checkpoint(second) == {"last_analysis": {feature: "b"}, "failed_analysis": FIRST_FAILURE}


@pytest.mark.usefixtures("two_projects", "short_file")
def test_three_failed_syncs_skip_the_same_analysis_from_the_fourth(client: Client, requests_mock: Mocker) -> None:
    saved = list(sync(client))[-1]
    assert checkpoint(saved) == {"last_analysis": {OTHER: "b"}, "failed_analysis": FIRST_FAILURE}
    for count in (2, 3):
        requests_mock.reset_mock()
        error, first, saved = sync(client, saved.state)
        assert error.record.data["record_type"] == "incomplete"
        assert error.record.data["analysis_id"] == "b"
        assert error.record.data["project_key"] == "sample"
        lines = [r for r in requests_mock.request_history if r.path.endswith("/sources/lines")]
        assert [r.qs["branch"] for r in lines] == [["main"], ["main"]]
        failure = {MAIN: {"analysis_id": "b", "count": count}}
        assert checkpoint(first) == {"last_analysis": {OTHER: "b"}, "failed_analysis": failure}
        assert checkpoint(saved) == checkpoint(first)

    requests_mock.reset_mock()
    resumed = list(sync(client, saved.state))

    assert [checkpoint(m) for m in resumed] == [checkpoint(saved)] * 2
    assert {r.path.rsplit("/api/", 1)[1] for r in requests_mock.request_history} == {
        "metrics/search",
        "components/search",
        "project_branches/list",
        "project_analyses/search",
    }


@pytest.mark.usefixtures("short_file")
def test_new_analysis_starts_its_own_failure_count(client: Client, requests_mock: Mocker) -> None:
    state = None
    for _ in range(3):
        _, saved = sync(client, state)
        state = saved.state
    assert checkpoint(saved)["failed_analysis"] == {MAIN: {"analysis_id": "b", "count": 3}}

    requests_mock.get(URL + "project_analyses/search", json={"analyses": [{"key": "c", "revision": "same"}]})
    error, final = sync(client, state)
    assert error.record.data["record_type"] == "incomplete"
    assert error.record.data["analysis_id"] == "c"
    assert checkpoint(final) == {"last_analysis": {}, "failed_analysis": {MAIN: {"analysis_id": "c", "count": 1}}}


@pytest.mark.usefixtures("short_file")
def test_new_analysis_replaces_a_failure(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    saved = list(sync(client))[-1]
    assert checkpoint(saved)["failed_analysis"] == FIRST_FAILURE
    requests_mock.get(URL + "project_analyses/search", json={"analyses": [{"key": "c", "revision": "same"}]})
    requests_mock.get(URL + "sources/lines?from=3", json=api["sources/lines-next"])
    *records, final = sync(client, saved.state)

    assert {m.record.data["analysis_id"] for m in records} == {"c"}
    assert sum(m.record.data["record_type"] == "coverage" for m in records) == 3
    assert records[-1].record.data["record_type"] == "complete"
    assert checkpoint(final) == {"last_analysis": {MAIN: "c"}, "failed_analysis": {}}


@pytest.mark.usefixtures("short_file")
@pytest.mark.parametrize("vanished", [False, True])
def test_changed_analysis_overrides_a_file_error(
    client: Client, api: dict[str, Object], requests_mock: Mocker, vanished: bool
) -> None:
    page = api["project_analyses/search"]
    latest = {"analyses": [] if vanished else page["analyses"][1:]}
    requests_mock.get(URL + "project_analyses/search", [{"json": page}, {"json": latest}])
    error, final = sync(client)

    assert error.record.data["record_type"] == "incomplete"
    assert error.record.data["analysis_id"] == "b"
    assert json.loads(error.record.data["metadata"]) == {"reason": "analysis_changed"}
    assert checkpoint(final) == {"last_analysis": {}, "failed_analysis": {}}


@pytest.mark.usefixtures("two_projects")
@pytest.mark.parametrize("failure", [429, 500, 502, 503, 504, requests.Timeout])
def test_exhausted_retries_preserve_only_the_first_checkpoint(
    client: Client, requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch, failure: int | type[requests.Timeout]
) -> None:
    monkeypatch.setattr("source_sonarqube.api.sleep", lambda _: None)
    path = URL + "measures/component_tree?component=other"
    response = {"status_code": failure} if isinstance(failure, int) else {"exc": failure}
    attempts = requests_mock.get(path, **response)
    requests_mock.get(URL + "project_analyses/search?project=other", [{"json": {"analyses": [{"key": "b"}]}}, response])
    messages = []
    with pytest.raises(AirbyteTracedException, match="exhausted its retries"):
        messages.extend(sync(client))

    assert attempts.call_count == 3
    assert all(m.record.data["project_key"] == "sample" for m in messages[:-1])
    assert messages[-2].record.data["record_type"] == "complete"
    assert checkpoint(messages[-1]) == {"last_analysis": {MAIN: "b"}, "failed_analysis": {}}


@pytest.mark.usefixtures("two_projects")
@pytest.mark.parametrize("during_recheck", [False, True])
def test_http_401_stops_the_stream_at_the_last_checkpoint(
    client: Client, api: dict[str, Object], requests_mock: Mocker, during_recheck: bool
) -> None:
    lines = URL + "sources/lines?from=1"
    if during_recheck:
        requests_mock.get(lines, [{"json": api["sources/lines"]}, {"json": api["sources/empty"]}])
        path = "project_analyses/search"
        endpoint = requests_mock.get(URL + path + "?project=other", [{"json": api[path]}, {"status_code": 401}])
    else:
        path = "sources/lines"
        endpoint = requests_mock.get(lines, [{"json": api[path]}, {"status_code": 401}])

    messages = []
    with pytest.raises(AirbyteTracedException, match=f"{path} returned HTTP 401"):
        messages.extend(sync(client))

    assert endpoint.call_count == 2
    assert requests_mock.last_request.path.endswith("/" + path)
    assert all(m.record.data["project_key"] == "sample" for m in messages[:-1])
    assert messages[-2].record.data["record_type"] == "complete"
    assert checkpoint(messages[-1]) == {"last_analysis": {MAIN: "b"}, "failed_analysis": {}}


@pytest.mark.usefixtures("two_projects")
@pytest.mark.parametrize("error", ["retry", "disk", "inventory", "branch"])
def test_failed_partition_records_the_reason_and_continues(
    client: Client, api: dict[str, Object], requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch, error: str
) -> None:
    monkeypatch.setattr("source_sonarqube.api.sleep", lambda _: None)
    if error == "retry":
        requests_mock.get(
            URL + "sources/scm",
            [{"status_code": 500}] * 3 + [{"json": api["sources/scm"]}, {"json": api["sources/scm-next"]}],
        )
    elif error == "disk":
        files = iter([False, True])

        def spool() -> object:
            if not next(files):
                raise OSError(28, "private")
            return tempfile.TemporaryFile()

        monkeypatch.setattr("source_sonarqube.snapshots.TemporaryFile", spool)
    elif error == "inventory":
        requests_mock.get(URL + "sources/lines?branch=main", status_code=403)
        tree = api["components/tree"]
        requests_mock.get(URL + "components/tree?branch=main", [{"json": tree}, {"json": tree | {"components": []}}])
    else:
        requests_mock.get(URL + "project_branches/list?project=sample", status_code=400)
    messages = list(sync(client))
    failed = next(
        m.record.data for m in messages if m.type == Type.RECORD and m.record.data["record_type"] == "incomplete"
    )
    assert failed["project_key"] == "sample"
    reason = json.loads(failed["metadata"])["reason"]
    assert {"retry": "exhausted", "disk": "storage", "inventory": "Incomplete", "branch": "400"}[error] in reason
    assert "private" not in reason
    assert checkpoint(messages[-1]) == {
        "last_analysis": {OTHER: "b"},
        "failed_analysis": {} if error == "branch" else FIRST_FAILURE,
    }


@pytest.mark.parametrize("after", [False, True])
@pytest.mark.parametrize(
    "busy", [{"queue": [{"status": "PENDING"}]}, {"queue": [], "current": {"status": "IN_PROGRESS"}}]
)
def test_busy_compute_engine_defers_without_failure(
    client: Client, api: dict[str, Object], requests_mock: Mocker, after: bool, busy: Object
) -> None:
    idle = {"json": api["ce/component"]}
    requests_mock.get(URL + "ce/component", ([idle] if after else []) + [{"json": busy}, idle])
    error, state = sync(client)
    assert json.loads(error.record.data["metadata"]) == {"reason": "analysis_in_progress"}
    assert checkpoint(state) == {
        "last_analysis": {},
        "failed_analysis": {MAIN: {"analysis_id": "b", "count": 0, "deferrals": 1}},
    }
    assert any(r.path.endswith("sources/lines") for r in requests_mock.request_history) == after
    assert list(sync(client, state.state))[-2].record.data["record_type"] == "complete"


@pytest.mark.usefixtures("short_file")
def test_failed_attempts_have_distinct_keys_and_each_skip_logs_the_scope(
    client: Client, caplog: pytest.LogCaptureFixture
) -> None:
    state = None
    keys = set()
    for _ in range(3):
        error, saved = sync(client, state)
        keys.add(error.record.data["unique_key"])
        state = saved.state
    assert len(keys) == 3
    for _ in range(2):
        caplog.clear()
        list(sync(client, state))
        skips = [r for r in caplog.records if getattr(r, "analysis_id", None) == "b"]
        assert [(r.project_key, r.branch) for r in skips] == [("sample", "main")]
        message = json.loads(AirbyteLogFormatter().format(skips[0]))["log"]["message"]
        assert json.loads(message)["analysis_id"] == "b"


def test_pruning_requires_complete_lists_and_the_getter_reuses_state(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    stream = Snapshots(client)
    stale = json.dumps(["sample", "removed"])
    stream.state = {
        "last_analysis": {MAIN: "b", OTHER: "a", stale: "a"},
        "failed_analysis": {stale: {"analysis_id": "a", "count": 1}},
    }
    saved = stream.state
    assert stream.state is saved
    for index, name in enumerate(("sample", "other"), 1):
        requests_mock.get(
            URL + f"components/search?p={index}",
            json={
                "paging": {"pageIndex": index, "pageSize": 1, "total": 2 if index == 1 else 3},
                "components": [{"key": name}],
            },
        )
    with pytest.raises(AirbyteTracedException):
        list(sync(client))
    assert not any(r.path.endswith("project_branches/list") for r in requests_mock.request_history)
    requests_mock.get(URL + "components/search", json=api["components/search"])
    requests_mock.get(URL + "project_branches/list", status_code=400)
    list(stream.read_records(SyncMode.incremental))
    assert stream.state["last_analysis"] == {MAIN: "b", stale: "a"}
    requests_mock.get(URL + "project_branches/list", json=api["project_branches/list"])
    list(stream.read_records(SyncMode.incremental))
    assert stream.state == {"last_analysis": {MAIN: "b"}, "failed_analysis": {}}
    assert OTHER in saved["last_analysis"]


@pytest.mark.parametrize("status", [501, 505, 507, 511])
def test_permanent_server_errors_do_not_retry(
    client: Client, requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch, status: int
) -> None:
    monkeypatch.setattr("source_sonarqube.api.sleep", lambda _: None)
    requests_mock.get(URL + "metrics/search", status_code=status)
    with pytest.raises(ReadError, match=str(status)):
        client.get("metrics/search")
    assert requests_mock.call_count == 1


@pytest.mark.usefixtures("short_file")
def test_busy_engine_overrides_read_errors(client: Client, api: dict[str, Object], requests_mock: Mocker) -> None:
    requests_mock.get(
        URL + "ce/component", [{"json": api["ce/component"]}, {"json": {"queue": [{"status": "PENDING"}]}}]
    )
    error, state = sync(client)
    assert json.loads(error.record.data["metadata"]) == {"reason": "analysis_in_progress"}
    assert checkpoint(state) == {
        "last_analysis": {},
        "failed_analysis": {MAIN: {"analysis_id": "b", "count": 0, "deferrals": 1}},
    }


def test_empty_project_list_clears_the_persisted_checkpoint(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    saved = list(sync(client))[-1]
    requests_mock.get(
        URL + "components/search", json={"paging": {"pageIndex": 1, "pageSize": 100, "total": 0}, "components": []}
    )
    messages = list(sync(client, saved.state))
    assert checkpoint(messages[-1]) == {"last_analysis": {}, "failed_analysis": {}}


def test_compute_endpoint_retries_do_not_mask_a_successful_analysis_recheck(
    client: Client, api: dict[str, Object], requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr("source_sonarqube.api.sleep", lambda _: None)
    requests_mock.get(URL + "ce/component", status_code=503)
    error, state = sync(client)
    assert "ce/component" in error.record.data["metadata"]
    assert checkpoint(state)["failed_analysis"] == FIRST_FAILURE
