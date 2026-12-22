"""The dbt memory alert reads the latest build of each model.

The builds are real queries with the comment, the log comment and the memory limit
that dbt gives them, so `system.query_log` holds what ClickHouse writes for a sync.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any
from uuid import uuid4

import pytest
import yaml
from clickhouse_connect.driver.exceptions import DatabaseError
from insight_datapath import clickhouse as ch
from insight_datapath.instance import InstanceConfig

REPO_ROOT = Path(__file__).resolve().parents[3]
GRAFANA_VALUES = REPO_ROOT / "deploy/gitops/system/grafana/values.yaml"
RULE_UID = "insight-dbt-model-memory"

MEMORY_LIMIT_BYTES = 100_000_000
CHEAP = "SELECT 1"
EXPENSIVE = "SELECT length(groupArray(randomPrintableASCII(100))) FROM numbers(200000)"
OVER_LIMIT = "SELECT uniqExact(number) FROM numbers(50000000)"


def _rule() -> dict[str, Any]:
    values = yaml.safe_load(GRAFANA_VALUES.read_text(encoding="utf-8"))
    for group in values["alerting"]["rules.yaml"]["groups"]:
        for rule in group["rules"]:
            if rule["uid"] == RULE_UID:
                return rule
    raise AssertionError(f"no rule {RULE_UID} in {GRAFANA_VALUES}")


@pytest.fixture
def model() -> str:
    """A name of its own per case: the rows of query_log stay after the test."""
    return f"probe_{uuid4().hex}"


def _run(
    cfg: InstanceConfig, model: str, build: int, sql: str, limit: int = MEMORY_LIMIT_BYTES
) -> None:
    settings = {
        "log_comment": f"insight:sync={model}:stage=gold:pod={build}",
        "max_memory_usage": limit,
        "max_threads": 1,
    }
    comment = f'/* {{"app": "dbt", "node_id": "model.ingestion.{model}"}} */'
    with ch.client(cfg) as connection:
        connection.query(f"{comment} {sql}", settings=settings)


def _memory_percent(cfg: InstanceConfig, model: str) -> float | None:
    ch.execute(cfg, "SYSTEM FLUSH LOGS")
    rows = ch.query(cfg, _rule()["data"][0]["model"]["rawSql"])
    return dict(rows).get(model)


def _limit_percent() -> float:
    return _rule()["data"][1]["model"]["conditions"][0]["evaluator"]["params"][0]


def test_a_model_close_to_its_limit_fires(instance_cfg: InstanceConfig, model: str) -> None:
    _run(instance_cfg, model, 1, EXPENSIVE)

    percent = _memory_percent(instance_cfg, model)

    assert percent is not None and _limit_percent() < percent <= 100, percent


def test_a_model_that_clickhouse_stopped_at_its_limit_fires(
    instance_cfg: InstanceConfig, model: str
) -> None:
    with pytest.raises(DatabaseError, match="MEMORY_LIMIT_EXCEEDED"):
        _run(instance_cfg, model, 1, OVER_LIMIT)

    assert _memory_percent(instance_cfg, model) == 100


def test_a_later_cheap_statement_does_not_hide_the_expensive_one_of_its_build(
    instance_cfg: InstanceConfig, model: str
) -> None:
    _run(instance_cfg, model, 1, EXPENSIVE)
    _run(instance_cfg, model, 1, CHEAP)

    percent = _memory_percent(instance_cfg, model)

    assert percent is not None and percent > _limit_percent(), percent


def test_a_newer_build_below_the_limit_clears_the_alert(
    instance_cfg: InstanceConfig, model: str
) -> None:
    _run(instance_cfg, model, 1, EXPENSIVE)
    _run(instance_cfg, model, 2, CHEAP)

    percent = _memory_percent(instance_cfg, model)

    assert percent is not None and percent < _limit_percent(), percent


def test_a_query_without_a_limit_is_ignored(instance_cfg: InstanceConfig, model: str) -> None:
    _run(instance_cfg, model, 1, EXPENSIVE, limit=0)

    assert _memory_percent(instance_cfg, model) is None
