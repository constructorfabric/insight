import json
import logging
from dataclasses import replace

import pytest
from airbyte_cdk.models import SyncMode
from conftest import TENANT, URL
from pydantic import HttpUrl
from requests_mock import Mocker
from source_sonarqube.api import Client, Object, Page, Paging, ReadError
from source_sonarqube.catalogue import catalogue
from source_sonarqube.projects import projects, search
from source_sonarqube.records import Scope
from source_sonarqube.source import SonarQube


def test_discovery_and_check_untouched_by_empty_catalog(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    source = SonarQube()
    config = client.config.model_dump()
    logger = logging.getLogger()
    config["sonarqube_token"] = "example"
    assert source.spec(logger).connectionSpecification["properties"]["sonarqube_token"]["airbyte_secret"]
    discovered = source.discover(logger, config)
    assert [s.name for s in discovered.streams] == ["project_data", "file_snapshots", "catalogue"]
    assert [s.default_cursor_field for s in discovered.streams if s.source_defined_cursor] == [
        ["project_key"],
        ["analysis_id"],
        ["unique_key"],
    ]
    for stream in discovered.streams:
        assert stream.source_defined_primary_key == [["unique_key"]]
        assert "insight_source_id" in stream.json_schema["properties"]
    assert source.check_connection(logger, config) == (True, None)
    assert requests_mock.last_request.headers["Authorization"] == "Bearer example"
    streams = source.streams(config)
    for stream in streams:
        records = list(stream.read_records(sync_mode=SyncMode.full_refresh))
        assert records
        for record in records:
            assert record["insight_tenant_id"] == TENANT and record["insight_source_id"] == "source"
            assert set(record) == set(stream.get_json_schema()["properties"])
            assert record["unique_key"]
            assert record["unique_key"].startswith(f"{TENANT}-source-")


@pytest.mark.parametrize("tenant", ["a-b", "00000000-0000-0000-0000-000000000000"])
def test_invalid_tenant_cannot_form_a_key(client: Client, tenant: str) -> None:
    config = client.config.model_dump() | {"insight_tenant_id": tenant}
    with pytest.raises(ReadError, match="insight_tenant_id"):
        SonarQube().streams(config)


def test_key_preserves_scope_boundaries_and_ignores_payload(client: Client) -> None:
    scope = Scope(client, "a-b", branch="c", analysis="r1")
    file = 'src/файл-"1".py'
    key = scope.record("coverage", {"lineHits": 0}, file=file, line=7)["unique_key"]
    assert key == f'{TENANT}-source-["a-b","c","","r1","coverage","src/файл-\\"1\\".py",7]'
    assert key == scope.record("coverage", {"lineHits": 1}, file=file, line=7)["unique_key"]
    other = replace(scope, project="a", branch="b-c")
    assert key != other.record("coverage", {}, file=file, line=7)["unique_key"]
    assert key != scope.record("coverage", {}, file=file, line=8)["unique_key"]


def test_source_and_scope_are_part_of_record_identity(client: Client) -> None:
    root = Scope(client, "p")
    other = Client(client.config.model_copy(update={"insight_source_id": "other"}))
    scopes = [root, replace(root, client=other), replace(root, branch="7"), replace(root, pull_request="7")]
    assert len({s.record("x", {})["unique_key"] for s in scopes}) == 4


def test_same_revision_keeps_both_gate_results_and_separate_issue_histories(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    data = list(projects(client))
    assert {r["analysis_id"] for r in data if r["record_type"] == "gate_result"} == {"a", "b"}
    assert {r.qs["analysisid"][0] for r in requests_mock.request_history if "analysisid" in r.qs} == {"a", "b"}
    assert {r["pull_request"] for r in data if r["record_type"] == "issue"} == {"", "7"}
    assert any("MAJOR" in r["metadata"] for r in data if r["record_type"] == "issue_history")
    assert any("comment" in r["metadata"] for r in data if r["record_type"] == "hotspot_review")
    assert any("comment" in r["metadata"] for r in data if r["record_type"] == "issue")
    points = [json.loads(r["metadata"])["point"] for r in data if r["record_type"] == "metric_history"]
    assert [p.get("value") for p in points] == [None, "0", "1"]
    assert len({r["unique_key"] for r in data if r["record_type"] == "task"}) == 2


def test_denied_history_and_unavailable_prs_are_explicit(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    requests_mock.get(URL + "ce/activity", status_code=403)
    requests_mock.get(URL + "project_pull_requests/list", status_code=404)
    records = {r["record_type"]: json.loads(r["metadata"]) for r in projects(client)}
    assert records["queue"]["queue"] == []
    assert records["task_history"] == {"available": False, "status": 403}
    assert records["unavailable"]["operation"] == "project_pull_requests/list"
    assert records["analysis"]


def test_catalogue_keeps_rule_defaults_overrides_and_inactive_rules(client: Client, api: dict[str, Object]) -> None:
    records = list(catalogue(client))
    rules = [json.loads(r["metadata"]) for r in records if r["record_type"] == "rule"]
    assert {r["catalog"]["key"] for r in rules} == {"active", "inactive"}
    assert rules[0]["detail"]["rule"]["params"][0]["defaultValue"] == "5"
    active = next(json.loads(r["metadata"]) for r in records if r["record_type"] == "active_rule")
    assert active["settings"][0]["params"][0]["value"] == "3"
    assert any(r["record_type"] == "profile_change" for r in records)


@pytest.mark.parametrize(
    "url",
    [
        "http://example.test",
        str(HttpUrl.build(scheme="https", host="example.test", username="user", password="example")),
        "https://example.test/?q=example",
    ],
)
def test_check_refuses_unsafe_urls_without_echoing_secrets(client: Client, url: str) -> None:
    config = client.config.model_dump() | {"sonarqube_url": url}
    ok, message = SonarQube().check_connection(logging.getLogger(), config)
    assert not ok and "example" not in message


def test_retry_limit_and_invalid_response_do_not_leak_body(client: Client, requests_mock: Mocker) -> None:
    requests_mock.get(URL + "metrics/search", status_code=429, headers={"Retry-After": "0"})
    with pytest.raises(ReadError, match="retries"):
        client.get("metrics/search")
    assert requests_mock.call_count == 3
    requests_mock.get(URL + "metrics/search", text="sensitive")
    with pytest.raises(ReadError, match="json_invalid") as error:
        client.get("metrics/search")
    assert "sensitive" not in str(error.value)
    requests_mock.get(URL + "metrics/search", status_code=401)
    with pytest.raises(ReadError, match="401"):
        client.get("metrics/search")


def test_later_page_failure_never_looks_like_end_of_data(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    path = URL + "metrics/search"
    metrics = api["metrics/search"]["metrics"][:2]
    first = api["metrics/search"] | {"ps": 1, "total": 2, "metrics": metrics[:1]}
    second = first | {"p": 2, "metrics": metrics[1:]}
    requests_mock.get(path + "?p=1", json=first)
    requests_mock.get(path + "?p=2", [{"status_code": 503, "headers": {"Retry-After": "0"}}] * 3 + [{"json": second}])
    with pytest.raises(ReadError, match="retries"):
        list(client.items("metrics/search", "metrics"))
    assert list(client.items("metrics/search", "metrics")) == metrics
    requests_mock.get(path + "?p=2", json=first)
    with pytest.raises(ReadError, match="pagination"):
        list(client.items("metrics/search", "metrics"))


@pytest.mark.parametrize(("total", "size"), [(4, 2), (3, 3)])
def test_pages_reject_changed_pagination(client: Client, requests_mock: Mocker, total: int, size: int) -> None:
    first = Paging(pageIndex=1, pageSize=2, total=3)
    second = Paging(pageIndex=2, pageSize=size, total=total)
    path = "components/search"
    requests_mock.get(URL + path, [{"json": Page(paging=p).model_dump(mode="json")} for p in (first, second)])
    pages = client.pages(path)
    next(pages)
    with pytest.raises(ReadError, match="changed"):
        next(pages)


def test_pages_reach_partial_page_beyond_100000(client: Client, monkeypatch: pytest.MonkeyPatch) -> None:
    first = Page(p=1, ps=100, total=10_000_001).model_dump(mode="json", exclude_none=True)

    def get(path: str, *, p: int, ps: int) -> Object:
        return first | {"p": p}

    monkeypatch.setattr(client, "get", get)
    assert sum(1 for _ in client.pages("metrics/search")) == 100_001


@pytest.mark.parametrize("group", ["issues", "hotspots"])
def test_large_search_reads_keys_then_fetches_full_details(
    client: Client, api: dict[str, Object], requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch, group: str
) -> None:
    monkeypatch.setattr("source_sonarqube.projects.SEARCH_LIMIT", 0)
    body = api[group + "/search"]
    requests_mock.get(URL + group + "/list", json=body)
    scope = Scope(client, "sample", branch="feature")
    filters = {"resolved": "true"} if group == "issues" else {"status": "REVIEWED"}
    assert list(search(scope, group, **filters)) == body[group]
    first, index, details = requests_mock.request_history
    assert first.path.endswith("/search")
    assert index.path.endswith("/list") and index.qs["branch"] == ["feature"]
    assert details.qs[group] == [body[group][0]["key"]]
    assert "status" not in details.qs
    if group == "issues":
        assert details.qs["additionalfields"] == ["_all"]


def test_rule_details_come_from_search_even_when_show_is_denied(
    client: Client, api: dict[str, Object], requests_mock: Mocker
) -> None:
    requests_mock.get(URL + "rules/show?key=active", status_code=403)
    records = list(catalogue(client))
    assert len([r for r in records if r["record_type"] == "rule"]) == 2
    assert not any(r["record_type"] == "rule_summary" for r in records)
    search_request = next(
        r for r in requests_mock.request_history if r.path.endswith("rules/search") and "activation" not in r.qs
    )
    assert {"params", "descriptionsections", "updatedat", "actives"} <= set(search_request.qs["f"][0].split(","))


@pytest.mark.parametrize("path", ["components/search", "components/tree"])
def test_project_inventory_rejects_duplicate_components(
    client: Client, api: dict[str, Object], requests_mock: Mocker, path: str
) -> None:
    empty = Paging(pageIndex=1, pageSize=100, total=0)
    requests_mock.get(URL + "project_analyses/search", json={"paging": empty.model_dump(), "analyses": []})
    paging = Paging(pageIndex=1, pageSize=100, total=2)
    component = api[path]["components"][-1]
    requests_mock.get(URL + path, json={"paging": paging.model_dump(), "components": [component, component]})
    if path == "components/search":
        with pytest.raises(ReadError, match="Duplicate component"):
            list(projects(client))
    else:
        assert any("Duplicate component" in r["metadata"] for r in projects(client) if r["record_type"] == "incomplete")


def test_items_reject_a_short_page_with_unchanged_total(client: Client, requests_mock: Mocker) -> None:
    for index in (1, 2):
        page = Page(p=index, ps=2, total=3).model_dump(exclude_none=True)
        requests_mock.get(URL + f"metrics/search?p={index}", json=page | {"metrics": [{"key": str(index)}]})
    with pytest.raises(ReadError, match="Incomplete results"):
        list(client.items("metrics/search", "metrics"))


def test_large_search_reads_all_pages_and_checks_detail_keys(
    client: Client, requests_mock: Mocker, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr("source_sonarqube.projects.SEARCH_LIMIT", 100)
    scope = Scope(client, "sample")
    issues = [{"key": str(i)} for i in range(101)]
    path = URL + "issues/search"
    requests_mock.get(path, json=Page(p=1, ps=100, total=101).model_dump(exclude_none=True))
    requests_mock.get(URL + "issues/list?p=1", json={"issues": issues[:100]})
    requests_mock.get(URL + "issues/list?p=2", json={"issues": issues[100:]})
    for start in range(0, len(issues), 50):
        batch = issues[start : start + 50]
        keys = ",".join(issue["key"] for issue in batch)
        page = Page(p=1, ps=100, total=len(batch)).model_dump(exclude_none=True)
        requests_mock.get(path + "?issues=" + keys, json=page | {"issues": batch})
    assert list(search(scope, "issues")) == issues

    wrong = Page(p=1, ps=100, total=1).model_dump(exclude_none=True)
    requests_mock.get(path + "?issues=100", json=wrong | {"issues": [{"key": "other"}]})
    with pytest.raises(ReadError, match="Incomplete issues details"):
        list(search(scope, "issues"))


@pytest.mark.parametrize(
    ("stream", "state", "fields", "error_type"),
    [
        (
            0,
            {"projects": {"private-project": {"scopes": {"private-branch": {"recent": {"private-id": 1}}}}}},
            ("scopes", "recent"),
            "string_type",
        ),
        (
            0,
            {"projects": {"private-project": {"failures": {"private-branch": {"count": "bad"}}}}},
            ("failures", "count"),
            "int_parsing",
        ),
        (
            1,
            {"failed_analysis": {"private-branch": {"analysis_id": "id", "count": -1}}},
            ("count",),
            "greater_than_equal",
        ),
        (1, {"last_analysis": {"private-branch": 1}}, (), "string_type"),
    ],
)
def test_state_errors_keep_field_names_and_hide_map_keys(
    client: Client, stream: int, state: Object, fields: tuple[str, ...], error_type: str
) -> None:
    with pytest.raises(ReadError) as error:
        SonarQube().streams(client.config.model_dump())[stream].state = state
    message = str(error.value)
    assert "private-" not in message
    assert error_type in message
    for field in fields:
        assert field in message


@pytest.mark.parametrize("index", [0, 1, 2])
@pytest.mark.parametrize("sliced", [False, True])
def test_full_refresh_replays_every_stream_with_saved_state(
    client: Client, api: dict[str, Object], index: int, sliced: bool
) -> None:
    source = SonarQube()
    config = client.config.model_dump()
    first = source.streams(config)[index]
    expected = list(first.read_records(SyncMode.incremental))
    stream = source.streams(config)[index]
    stream.state = first.state
    mode = SyncMode.full_refresh
    actual = []
    if sliced:
        for part in stream.stream_slices(sync_mode=mode, stream_state=first.state):
            actual.extend(stream.read_records(mode, stream_slice=part, stream_state=first.state))
    else:
        actual.extend(stream.read_records(mode, stream_state=first.state))
    assert expected and actual == expected
