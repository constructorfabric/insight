"""The stale-connector alert reads only the bronze rows its threshold can accept."""

from __future__ import annotations

import re
from pathlib import Path
from typing import Any

import yaml

REPO_ROOT = Path(__file__).resolve().parents[3]
GRAFANA_VALUES = REPO_ROOT / "deploy/gitops/system/grafana/values.yaml"
RULE_UID = "insight-connector-stale"

_WINDOW = re.compile(r"_airbyte_extracted_at > now\(\) - INTERVAL (\d+) HOUR")


def _rule() -> dict[str, Any]:
    values = yaml.safe_load(GRAFANA_VALUES.read_text(encoding="utf-8"))
    for group in values["alerting"]["rules.yaml"]["groups"]:
        for rule in group["rules"]:
            if rule["uid"] == RULE_UID:
                assert isinstance(rule, dict)
                return rule
    raise AssertionError(f"no rule {RULE_UID} in {GRAFANA_VALUES}")


def _model(rule: dict[str, Any], ref_id: str) -> dict[str, Any]:
    models: dict[str, dict[str, Any]] = {query["refId"]: query["model"] for query in rule["data"]}
    return models[ref_id]


def test_the_window_is_longer_than_the_threshold() -> None:
    """`dateDiff('hour')` counts hour boundaries, so a row passes a threshold of N hours
    at an age of N to N + 1 hours. A shorter window fires for a connector that is not stale."""
    rule = _rule()
    windows = _WINDOW.findall(_model(rule, "A")["rawSql"])
    assert len(windows) == 1, f"rule {RULE_UID} should bound the bronze rows once: {windows}"

    threshold = _model(rule, rule["condition"])["conditions"][0]["evaluator"]["params"][0]
    assert int(windows[0]) >= threshold + 1, (
        f"rule {RULE_UID} reads {windows[0]} h of rows for a threshold of {threshold} h"
    )
