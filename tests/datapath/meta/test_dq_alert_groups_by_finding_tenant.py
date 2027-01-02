"""The data-quality finding alert fires per check and per tenant of the finding.

The data-quality pod has the stream label `tenant_id` (the install tenant). LogQL
renames a parsed label with the same name, so the rule must extract the tenant
of the finding under its own name and group by it, and the route must too.
"""

from __future__ import annotations

import re
from pathlib import Path

import yaml

REPO_ROOT = Path(__file__).resolve().parents[3]
GRAFANA_VALUES = REPO_ROOT / "deploy/gitops/system/grafana/values.yaml"
RULE_UID = "insight-dq-finding"
FINDING_TENANT = "finding_tenant_id"


def _values() -> dict:
    return yaml.safe_load(GRAFANA_VALUES.read_text(encoding="utf-8"))


def _rule_expr() -> str:
    for group in _values()["alerting"]["rules.yaml"]["groups"]:
        for rule in group["rules"]:
            if rule["uid"] == RULE_UID:
                return rule["data"][0]["model"]["expr"]
    raise AssertionError(f"rule {RULE_UID} is missing")


def test_the_rule_extracts_the_finding_tenant_under_its_own_name() -> None:
    expr = _rule_expr()

    assert f'{FINDING_TENANT}="fields.tenant_id"' in expr
    assert not re.search(r'(?<![\w])tenant_id="fields\.tenant_id"', expr), (
        "tenant_id clashes with the stream label"
    )


def test_the_rule_groups_by_the_finding_tenant() -> None:
    by = re.search(r"\)\s*by\s*\(([^)]*)\)\s*$", _rule_expr().strip())

    assert by, "the rule has no by clause"
    assert FINDING_TENANT in [label.strip() for label in by.group(1).split(",")]


def test_the_data_quality_route_groups_by_the_finding_tenant() -> None:
    routes = _values()["alerting"]["policies.yaml"]["policies"][0]["routes"]
    data_quality = [
        r for r in routes if ["family", "=", "data-quality"] in r.get("object_matchers", [])
    ]

    assert len(data_quality) == 1
    assert FINDING_TENANT in data_quality[0]["group_by"]
