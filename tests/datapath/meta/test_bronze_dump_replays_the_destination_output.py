"""A replayed bronze dump leaves the relations the destination created, unchanged.

The probe works on a copy of one destination relation in a database of its own, so the
bronze other specs seed in the same session is never touched.
"""

from __future__ import annotations

from collections.abc import Iterator
from pathlib import Path

import pytest
from insight_datapath import bronze, bronze_cache
from insight_datapath import clickhouse as ch
from insight_datapath.bronze import BronzeDump, Relation, dump_bronze, restore_bronze
from insight_datapath.instance import InstanceConfig

PROBE = "bronze_probe_replay"
REPO_ROOT = Path(__file__).resolve().parents[3]


def _probe_part(dump: BronzeDump) -> tuple[dict[str, str], tuple[Relation, ...]]:
    databases = {name: ddl for name, ddl in dump.databases.items() if name == PROBE}
    return databases, tuple(r for r in dump.relations if r.database == PROBE)


@pytest.fixture
def probe(instance_cfg: InstanceConfig, warehouse_schema: int) -> Iterator[BronzeDump]:
    source = next(
        r for r in dump_bronze(instance_cfg, "probe").relations if r.engine == "ReplacingMergeTree"
    )
    ch.execute(instance_cfg, f"CREATE DATABASE IF NOT EXISTS `{PROBE}`")
    ch.execute(instance_cfg, source.ddl.replace(f"{source.database}.", f"{PROBE}.", 1))
    try:
        yield dump_bronze(instance_cfg, "probe")
    finally:
        ch.execute(instance_cfg, f"DROP DATABASE IF EXISTS `{PROBE}` SYNC")


def test_a_replay_heals_a_missing_database(instance_cfg: InstanceConfig, probe: BronzeDump) -> None:
    ch.execute(instance_cfg, f"DROP DATABASE `{PROBE}` SYNC")
    restore_bronze(instance_cfg, probe)

    assert _probe_part(dump_bronze(instance_cfg, "probe")) == _probe_part(probe)


def test_a_replay_heals_a_drifted_table(instance_cfg: InstanceConfig, probe: BronzeDump) -> None:
    (relation,) = _probe_part(probe)[1]
    ch.execute(
        instance_cfg, f"ALTER TABLE `{PROBE}`.`{relation.name}` ADD COLUMN probe_drift String"
    )
    restore_bronze(instance_cfg, probe)

    assert _probe_part(dump_bronze(instance_cfg, "probe")) == _probe_part(probe)


def test_a_replay_over_the_same_relations_changes_nothing(
    instance_cfg: InstanceConfig, probe: BronzeDump
) -> None:
    restore_bronze(instance_cfg, probe)

    assert dump_bronze(instance_cfg, "probe") == probe


@pytest.mark.parametrize(
    "body",
    [
        "not json",
        '{"key": "k", "clickhouse_version": "v", "databases": ["x"], "relations": []}',
        '{"key": "k", "clickhouse_version": "v", "databases": {}, "relations": []}',
    ],
)
def test_an_invalid_dump_is_a_cache_miss(
    instance_cfg: InstanceConfig, tmp_path: Path, body: str
) -> None:
    path = tmp_path / "k.json"
    path.write_text(body, encoding="utf-8")

    assert bronze._usable_dump(instance_cfg, path, "k") is None, f"should be a miss: {body!r}"


def test_an_instance_that_already_held_bronze_is_not_cached(
    instance_cfg: InstanceConfig,
    warehouse_schema: int,
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Connectors never drop a stream a tree no longer has, so such an instance can
    hold relations the current key does not describe."""
    monkeypatch.setenv(bronze_cache.CACHE_DIR_VAR, str(tmp_path))
    monkeypatch.setattr(bronze, "_run_connectors", lambda *_args, **_kwargs: None)

    bronze.create_bronze(instance_cfg, repo_root=REPO_ROOT, project="unused")

    assert not list(tmp_path.glob("*.json"))
