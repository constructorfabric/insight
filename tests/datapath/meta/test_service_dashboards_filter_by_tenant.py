"""The service dashboard lets an operator pick a tenant, and its tenant panels obey it.

Only the per-tenant request counter carries a tenant label. A panel that reads
it must filter by the `tenant` variable, or it shows the traffic of every
tenant under the one an operator picked.
"""

from __future__ import annotations

import json
import re
from pathlib import Path

import pytest
import yaml

REPO_ROOT = Path(__file__).resolve().parents[3]
GRAFANA_VALUES = REPO_ROOT / "deploy/gitops/system/grafana/values.yaml"

TENANT_COUNTER = "http_server_tenant_requests_total"
TENANT_QUERY = f"label_values({TENANT_COUNTER}, insight_tenant_id)"
SERVICE_DASHBOARDS = ["insight-red"]

_SELECTOR = re.compile(TENANT_COUNTER + r"\{(?P<matchers>[^}]*)\}")


def _dashboard(uid: str) -> dict:
    values = yaml.safe_load(GRAFANA_VALUES.read_text(encoding="utf-8"))
    return json.loads(values["dashboards"]["insight"][uid]["json"])


def _exprs(dashboard: dict) -> list[tuple[str, str]]:
    exprs = []
    for panel in dashboard["panels"]:
        exprs += [(panel["title"], target.get("expr", "")) for target in panel.get("targets") or []]
    return exprs


def _tenant_variable(dashboard: dict) -> dict:
    variables = [
        v
        for v in (dashboard.get("templating") or {}).get("list") or []
        if v.get("name") == "tenant"
    ]
    assert len(variables) == 1, (
        f"{dashboard['uid']} should define one tenant variable: {variables!r}"
    )
    return variables[0]


@pytest.mark.parametrize("uid", SERVICE_DASHBOARDS)
def test_the_tenant_variable_lists_the_tenants_of_the_request_counter(uid: str) -> None:
    variable = _tenant_variable(_dashboard(uid))

    assert variable["query"]["query"] == TENANT_QUERY
    assert variable["definition"] == TENANT_QUERY
    assert variable["includeAll"] and variable["multi"], (
        "an operator should compare tenants or see all of them"
    )
    assert variable["allValue"] == ".*"


@pytest.mark.parametrize("uid", SERVICE_DASHBOARDS)
def test_every_tenant_request_panel_filters_by_the_tenant_variable(uid: str) -> None:
    selectors = []
    for title, expr in _exprs(_dashboard(uid)):
        selectors += [(title, match["matchers"]) for match in _SELECTOR.finditer(expr)]
    assert selectors, f"{uid} should show requests per tenant"
    for title, matchers in selectors:
        assert 'insight_tenant_id=~"$tenant"' in matchers, (
            f"{title!r} reads {TENANT_COUNTER} without the tenant filter"
        )


@pytest.mark.parametrize("uid", SERVICE_DASHBOARDS)
def test_no_panel_reads_the_tenant_counter_without_a_label_selector(uid: str) -> None:
    exprs = _exprs(_dashboard(uid))

    bare = [expr for _, expr in exprs if re.search(TENANT_COUNTER + r"(?!\{)", expr)]
    assert bare == [], f"a bare {TENANT_COUNTER} mixes the tenants: {bare!r}"
