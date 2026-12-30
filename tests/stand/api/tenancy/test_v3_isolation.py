"""Each tenant reads and writes only its own v3 objects and warehouse rows (#4379).

    /api/v3   metrics, dashboards, folders, tags, pins, datasets, alerts, scoring roles
    /mcp/v3   list_definitions, get_definition, put_metric, run_metric, list_folders,
              list_datasets, list_alerts, get_alert, list_roles

Tenant A is the stand tenant, driven by `admin_operator`. Tenant B is the second
tenant, driven by `other_tenant_operator`, its only admin. Each tenant makes the
same set of objects under the same names: a dataset, two metrics, a dashboard, a
folder, a tag, a pin, an alert and a scoring role. A read or a write that drops the
tenant shows here as a foreign object in a list, a foreign object answered by its
id, or a row count of the other tenant.
"""

from __future__ import annotations

import json
from collections.abc import Iterator
from contextlib import ExitStack
from dataclasses import dataclass
from typing import Any, Final

import pytest
from insight_stand import ApiClient, Manifest, PersonaSession, scratch_name, v3_path
from insight_stand.scratch_identity import RUN_TAG

from ..v3.scoring_admin import ScoringAdmin, scoring_admin

A_OPERATOR: Final = "admin_operator"
B_OPERATOR: Final = "other_tenant_operator"

pytestmark = [
    pytest.mark.security,
    pytest.mark.requires_v3_core,
    pytest.mark.requires_seed(A_OPERATOR, B_OPERATOR),
]

#: Records each tenant writes to its dataset of the same name. Two counts, so a
#: read that mixes the tenants answers neither.
RECORDS: Final[dict[str, int]] = {"A": 3, "B": 5}
COMMITS: Final = {"database": "silver", "table": "class_git_commits"}
ALERT_DESTINATION: Final = "stand"


@dataclass(frozen=True)
class Estate:
    """The v3 objects of one tenant, and the clients that act as its admin."""

    label: str
    tenant: str
    client: ApiClient
    mcp: ScoringAdmin
    dataset: str
    records_metric: str
    commits_metric: str
    dashboard: str
    folder: str
    alert: str
    role: str

    @property
    def ids(self) -> tuple[str, ...]:
        return (
            self.records_metric,
            self.commits_metric,
            self.dashboard,
            self.folder,
            self.alert,
            self.role,
        )


@dataclass(frozen=True)
class Names:
    """The names both tenants give their objects."""

    dataset: str
    metric: str
    dashboard: str
    folder: str
    tag: str
    alert: str
    role: str


def _ok(response: Any) -> Any:
    assert 200 <= response.status_code < 300, f"{response.status_code}: {response.text[:400]}"
    return response.json() if response.text else None


def _gone(response: Any) -> None:
    assert response.status_code in (204, 404), f"{response.status_code}: {response.text[:400]}"


def _slow(session: PersonaSession) -> ApiClient:
    return ApiClient(
        base_url=session.client.base_url, session=session.client.session, timeout_s=180.0
    )


def _create_dataset(client: ApiClient, name: str, records: int) -> None:
    path = v3_path(f"/v1/datasets/{name}")
    _ok(
        client.put(
            path,
            json_body={
                "title": "Example tenancy records",
                "fields": [{"name": "n", "path": "n", "type": "int"}],
            },
        )
    )
    batch = [{"key": f"record-{index}", "raw_data": {"n": index}} for index in range(records)]
    stored = _ok(
        client.post(v3_path("/v1/raw-data/batch"), params={"dataset": name}, json_body=batch)
    )
    assert stored["stored"] == records, stored


def _create_metric(client: ApiClient, name: str, body: dict[str, Any]) -> str:
    created = _ok(client.post(v3_path("/v1/metrics"), json_body={"name": name, "body": body}))
    return str(created["id"])


def _records_body(dataset: str) -> dict[str, Any]:
    return {"dataset": dataset, "fields": [{"agg": "count", "type": "int", "as_name": "records"}]}


def _commits_body() -> dict[str, Any]:
    return {
        **COMMITS,
        "fields": [
            {"column": "insight_tenant_id", "type": "string", "as_name": "tenant"},
            {"column": "commit_hash", "type": "int", "agg": "count", "as_name": "commits"},
        ],
        "group_by": ["tenant"],
    }


def _build(
    restore: ExitStack, label: str, tenant: str, session: PersonaSession, names: Names
) -> Estate:
    client = _slow(session)
    mcp = scoring_admin(session)

    restore.callback(lambda: _gone(client.delete(v3_path(f"/v1/datasets/{names.dataset}"))))
    _create_dataset(client, names.dataset, RECORDS[label])

    records_metric = _create_metric(client, names.metric, _records_body(names.dataset))
    restore.callback(lambda: _gone(client.delete(v3_path(f"/v1/metrics/{records_metric}"))))
    commits_metric = _create_metric(client, names.metric, _commits_body())
    restore.callback(lambda: _gone(client.delete(v3_path(f"/v1/metrics/{commits_metric}"))))

    board = {"title": "Example tenancy board", "items": [{"heading": "Example"}]}
    created = client.post(
        v3_path("/v1/dashboards"), json_body={"name": names.dashboard, "body": board}
    )
    dashboard = str(_ok(created)["id"])
    restore.callback(lambda: _gone(client.delete(v3_path(f"/v1/dashboards/{dashboard}"))))
    _ok(client.put(v3_path(f"/v1/dashboards/{dashboard}/tags"), json_body={"tags": [names.tag]}))
    _ok(client.put(v3_path(f"/v1/pins/{dashboard}")))
    restore.callback(lambda: _gone(client.delete(v3_path(f"/v1/pins/{dashboard}"))))

    folder = str(_ok(client.post(v3_path("/v1/folders"), json_body={"name": names.folder}))["id"])
    restore.callback(lambda: _gone(client.delete(v3_path(f"/v1/folders/{folder}"))))
    _ok(client.put(v3_path(f"/v1/folders/{folder}/dashboards/{dashboard}")))

    rule = {
        "name": names.alert,
        "metric": records_metric,
        "condition": {"rows": "one", "where": {"column": "records", "op": ">", "value": 1000}},
        "interval_secs": 3600,
        "destination": ALERT_DESTINATION,
        "enabled": False,
    }
    alert = str(_ok(client.post(v3_path("/v1/alerts"), json_body=rule))["id"])
    restore.callback(lambda: _gone(client.delete(v3_path(f"/v1/alerts/{alert}"))))

    role = str(mcp.call("create_role", {"name": names.role})["id"])
    restore.callback(mcp.call, "delete_role", {"role_id": role})
    config = v3_path("/v1/scoring/config")
    formula = _ok(client.get(config, params={"role": role}))["config"]
    _ok(client.put(config, params={"role": role}, json_body=formula))

    return Estate(
        label=label,
        tenant=tenant,
        client=client,
        mcp=mcp,
        dataset=names.dataset,
        records_metric=records_metric,
        commits_metric=commits_metric,
        dashboard=dashboard,
        folder=folder,
        alert=alert,
        role=role,
    )


@pytest.fixture(scope="module")
def estates(
    admin_operator_session: PersonaSession,
    other_tenant_operator_session: PersonaSession,
    stand_manifest: Manifest,
) -> Iterator[tuple[Estate, Estate]]:
    other = stand_manifest.tenants.other
    assert other is not None, "the stand was seeded without the second tenant"
    names = Names(
        dataset=f"tenancy_{RUN_TAG}",
        metric=scratch_name("tenancy-metric"),
        dashboard=scratch_name("tenancy-board"),
        folder=scratch_name("tenancy-folder"),
        tag=f"tenancy-{RUN_TAG}",
        alert=scratch_name("tenancy-alert"),
        role=scratch_name("tenancy-role"),
    )

    with ExitStack() as restore:
        a = _build(restore, "A", stand_manifest.tenant, admin_operator_session, names)
        b = _build(restore, "B", other, other_tenant_operator_session, names)
        yield a, b


def _pairs(estates: tuple[Estate, Estate]) -> tuple[tuple[Estate, Estate], ...]:
    a, b = estates
    return ((a, b), (b, a))


def _text(value: Any) -> str:
    return json.dumps(value)


LISTINGS: Final = (
    ("metrics", "/v1/metrics", ("records_metric", "commits_metric")),
    ("dashboards", "/v1/dashboards", ("dashboard",)),
    ("folders", "/v1/folders", ("folder",)),
    ("pins", "/v1/pins", ("dashboard",)),
    ("alerts", "/v1/alerts", ("alert",)),
)


@pytest.mark.parametrize(("kind", "path", "fields"), LISTINGS, ids=[row[0] for row in LISTINGS])
def test_a_listing_holds_only_the_callers_own_objects(
    estates: tuple[Estate, Estate], kind: str, path: str, fields: tuple[str, ...]
) -> None:
    for own, foreign in _pairs(estates):
        listed = _text(_ok(own.client.get(v3_path(path), params={"limit": 200})))

        for field in fields:
            assert getattr(own, field) in listed, (
                f"tenant {own.label} misses its own {kind}: {field}"
            )
            assert getattr(foreign, field) not in listed, (
                f"tenant {own.label} lists {kind} of tenant {foreign.label}: {field}"
            )


def test_a_tag_finds_only_the_callers_own_dashboard(estates: tuple[Estate, Estate]) -> None:
    for own, foreign in _pairs(estates):
        tags = _text(_ok(own.client.get(v3_path("/v1/tags"))))
        assert f"tenancy-{RUN_TAG}" in tags, f"tenant {own.label} misses its own tag: {tags[:300]}"

        tagged = _text(
            _ok(own.client.get(v3_path("/v1/dashboards"), params={"tags": f"tenancy-{RUN_TAG}"}))
        )
        assert own.dashboard in tagged, f"tenant {own.label} misses its own tagged dashboard"
        assert foreign.dashboard not in tagged, (
            f"tenant {own.label} finds the dashboard of tenant {foreign.label} by the shared tag"
        )


FOREIGN_READS: Final = (
    ("metric", "records_metric", "/v1/metrics/{id}"),
    ("dashboard", "dashboard", "/v1/dashboards/{id}"),
    ("dashboard widgets", "dashboard", "/v1/dashboards/{id}/widgets"),
    ("folder grants", "folder", "/v1/folders/{id}/grants"),
    ("alert", "alert", "/v1/alerts/{id}"),
)


@pytest.mark.parametrize(
    ("kind", "field", "template"), FOREIGN_READS, ids=[row[0] for row in FOREIGN_READS]
)
def test_an_object_of_the_other_tenant_answers_not_found(
    estates: tuple[Estate, Estate], kind: str, field: str, template: str
) -> None:
    for own, foreign in _pairs(estates):
        response = own.client.get(v3_path(template.format(id=getattr(foreign, field))))
        assert response.status_code == 404, (
            f"tenant {own.label} reads the {kind} of tenant {foreign.label}: "
            f"{response.status_code} {response.text[:300]}"
        )


def test_a_write_to_an_object_of_the_other_tenant_changes_nothing(
    estates: tuple[Estate, Estate],
) -> None:
    for own, foreign in _pairs(estates):
        writes = {
            "rename folder": own.client.request(
                "PATCH",
                v3_path(f"/v1/folders/{foreign.folder}"),
                json_body={"name": "Example renamed"},
            ),
            "replace metric": own.client.put(
                v3_path(f"/v1/metrics/{foreign.records_metric}"),
                json_body={"name": "Example replaced", "body": _records_body(own.dataset)},
            ),
            "delete dashboard": own.client.delete(v3_path(f"/v1/dashboards/{foreign.dashboard}")),
            "delete alert": own.client.delete(v3_path(f"/v1/alerts/{foreign.alert}")),
        }
        for write, response in writes.items():
            assert response.status_code == 404, (
                f"tenant {own.label} may {write} of tenant {foreign.label}: "
                f"{response.status_code} {response.text[:300]}"
            )

        _ok(foreign.client.get(v3_path(f"/v1/dashboards/{foreign.dashboard}")))
        _ok(foreign.client.get(v3_path(f"/v1/alerts/{foreign.alert}")))
        kept = _ok(foreign.client.get(v3_path(f"/v1/metrics/{foreign.records_metric}")))
        assert kept["body"] == _records_body(foreign.dataset), kept


def test_a_scoring_formula_of_the_other_tenant_stays_unseen(
    estates: tuple[Estate, Estate],
) -> None:
    for own, foreign in _pairs(estates):
        mine = _ok(own.client.get(v3_path("/v1/scoring/config"), params={"role": own.role}))
        theirs = _ok(own.client.get(v3_path("/v1/scoring/config"), params={"role": foreign.role}))

        assert mine["saved"], f"tenant {own.label} misses the formula of its own role: {mine}"
        assert not theirs["saved"], (
            f"tenant {own.label} reads the saved formula of a role of tenant {foreign.label}"
        )


def _records(rows: Any) -> int:
    (row,) = rows
    return int(row["records"])


def _rows(result: Any) -> list[dict[str, Any]]:
    columns = [column if isinstance(column, str) else column["key"] for column in result["columns"]]
    return [dict(zip(columns, row, strict=True)) for row in result["rows"]]


def test_a_dataset_of_the_same_name_holds_only_the_callers_own_records(
    estates: tuple[Estate, Estate],
) -> None:
    for own in estates:
        page = _ok(own.client.get(v3_path(f"/v1/datasets/{own.dataset}/records")))
        assert page["total"] == RECORDS[own.label], (
            f"tenant {own.label} reads {page['total']} records, its own {RECORDS[own.label]}"
        )

        run = _ok(own.client.post(v3_path(f"/v1/metrics/{own.records_metric}/run"), json_body={}))
        assert _records(_rows(run)) == RECORDS[own.label], (
            f"tenant {own.label} counts the rows of another tenant: {run}"
        )


def test_a_warehouse_metric_reads_only_the_rows_of_the_callers_tenant(
    estates: tuple[Estate, Estate],
) -> None:
    for own in estates:
        run = _ok(own.client.post(v3_path(f"/v1/metrics/{own.commits_metric}/run"), json_body={}))
        tenants = {str(row["tenant"]) for row in _rows(run)}

        assert tenants == {own.tenant}, (
            f"tenant {own.label} reads warehouse rows of the tenants {sorted(tenants)}"
        )


MCP_LISTINGS: Final = (
    ("list_definitions", {"kind": "metric", "limit": 200}, ("records_metric", "commits_metric")),
    ("list_definitions", {"kind": "dashboard", "limit": 200}, ("dashboard",)),
    ("list_folders", {}, ("folder",)),
    ("list_alerts", {}, ("alert",)),
    ("list_roles", {}, ("role",)),
)


@pytest.mark.parametrize(
    ("tool", "arguments", "fields"),
    MCP_LISTINGS,
    ids=[f"{row[0]}-{row[1].get('kind', 'all')}" for row in MCP_LISTINGS],
)
def test_an_mcp_listing_holds_only_the_callers_own_objects(
    estates: tuple[Estate, Estate], tool: str, arguments: dict[str, Any], fields: tuple[str, ...]
) -> None:
    for own, foreign in _pairs(estates):
        listed = _text(own.mcp.call(tool, arguments))

        for field in fields:
            assert getattr(own, field) in listed, (
                f"tenant {own.label}: {tool} misses its own {field}"
            )
            assert getattr(foreign, field) not in listed, (
                f"tenant {own.label}: {tool} lists {field} of tenant {foreign.label}"
            )


def test_the_mcp_dataset_of_the_same_name_is_the_callers_own(
    estates: tuple[Estate, Estate],
) -> None:
    for own in estates:
        run = own.mcp.call("run_metric", {"id": own.records_metric})
        assert _records(_rows(run)) == RECORDS[own.label], (
            f"tenant {own.label}: run_metric counts the rows of another tenant: {run}"
        )

        datasets = _text(own.mcp.call("list_datasets"))
        assert own.dataset in datasets, f"tenant {own.label}: list_datasets misses {own.dataset}"


def test_an_mcp_warehouse_run_reads_only_the_rows_of_the_callers_tenant(
    estates: tuple[Estate, Estate],
) -> None:
    for own in estates:
        run = own.mcp.call("run_metric", {"id": own.commits_metric})
        tenants = {str(row["tenant"]) for row in _rows(run)}

        assert tenants == {own.tenant}, (
            f"tenant {own.label}: run_metric reads warehouse rows of {sorted(tenants)}"
        )


MCP_FOREIGN: Final = (
    ("get_definition", lambda f: {"kind": "metric", "id": f.records_metric}),
    ("get_definition", lambda f: {"kind": "dashboard", "id": f.dashboard}),
    ("run_metric", lambda f: {"id": f.records_metric}),
    ("get_alert", lambda f: {"id": f.alert}),
    (
        "put_metric",
        lambda f: {"id": f.records_metric, "name": "Example replaced", "body": _commits_body()},
    ),
)


@pytest.mark.parametrize(
    ("tool", "arguments"),
    MCP_FOREIGN,
    ids=[f"{row[0]}-{index}" for index, row in enumerate(MCP_FOREIGN)],
)
def test_an_mcp_tool_refuses_an_object_of_the_other_tenant(
    estates: tuple[Estate, Estate], tool: str, arguments: Any
) -> None:
    for own, foreign in _pairs(estates):
        result = own.mcp.attempt(tool, arguments(foreign))
        assert result.get("isError"), (
            f"tenant {own.label}: {tool} answers an object of tenant {foreign.label}: "
            f"{_text(result)[:300]}"
        )

        kept = foreign.mcp.call("get_definition", {"kind": "metric", "id": foreign.records_metric})
        assert kept["body"] == _records_body(foreign.dataset), kept
