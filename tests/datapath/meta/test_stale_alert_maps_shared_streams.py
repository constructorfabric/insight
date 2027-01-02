"""The stale-connector alert reads each connector from its own bronze tables.

The rule joins a connector to `bronze_<connector>`. A connector that writes into the
namespace of another connector needs its tables keyed as that name in the rule.
"""

from __future__ import annotations

import re
from dataclasses import dataclass
from pathlib import Path

import pytest
import yaml

REPO_ROOT = Path(__file__).resolve().parents[3]
CONNECTORS_DIR = REPO_ROOT / "src/ingestion/connectors"
GRAFANA_VALUES = REPO_ROOT / "deploy/gitops/system/grafana/values.yaml"
RULE_UID = "insight-connector-stale"

_ARM = re.compile(r"\(_database, _table\) = \('([^']+)', '([^']+)'\), '([^']+)'")


@dataclass(frozen=True)
class SharedStream:
    connector: str
    database: str
    table: str

    @property
    def key(self) -> str:
        return _own_database(self.connector)


def _own_database(connector: str) -> str:
    # INVARIANT: equals the rule's join, concat('bronze_', replaceAll(connector, '-', '_')).
    return "bronze_" + connector.replace("-", "_")


def _streams(connector_dir: Path) -> list[str]:
    manifest = connector_dir / "connector.yaml"
    if manifest.exists():
        document = yaml.safe_load(manifest.read_text(encoding="utf-8")) or {}
        return [stream["name"] for stream in document.get("streams") or []]
    # A CDK connector loads `schemas/<stream>.json`; the destination names the table <stream>.
    return sorted(schema.stem for schema in connector_dir.glob("*/schemas/*.json"))


def _shared_streams(connectors_dir: Path = CONNECTORS_DIR) -> list[SharedStream]:
    shared: list[SharedStream] = []
    for path in sorted(connectors_dir.glob("*/*/descriptor.yaml")):
        document = yaml.safe_load(path.read_text(encoding="utf-8")) or {}
        name = document.get("name") or path.parent.name
        namespace = (document.get("connection") or {}).get("namespace")
        if not namespace or namespace == _own_database(name):
            continue
        streams = _streams(path.parent)
        assert streams, (
            f"{name} writes into {namespace}, but {path.parent} has no connector.yaml stream "
            "and no schemas/*.json: "
            "this guard cannot tell which tables the stale rule must key as its own"
        )
        shared.extend(SharedStream(name, namespace, stream) for stream in streams)
    return shared


def _rule_sql() -> str:
    values = yaml.safe_load(GRAFANA_VALUES.read_text(encoding="utf-8"))
    for group in values["alerting"]["rules.yaml"]["groups"]:
        for rule in group["rules"]:
            if rule["uid"] == RULE_UID:
                return rule["data"][0]["model"]["rawSql"]
    raise AssertionError(f"no rule {RULE_UID} in {GRAFANA_VALUES}")


def _rule_map() -> set[tuple[str, str, str]]:
    return set(_ARM.findall(_rule_sql()))


SHARED = _shared_streams()
RULE_MAP = _rule_map()


def test_the_guard_reads_both_sides() -> None:
    """An empty side would make the rules below vacuous."""
    assert SHARED, "no descriptor writes into the namespace of another connector"
    assert RULE_MAP, f"no `(_database, _table) = (...)` arm parsed out of rule {RULE_UID}"


@pytest.mark.parametrize("stream", SHARED, ids=lambda s: f"{s.connector}-{s.table}")
def test_a_shared_stream_is_keyed_as_its_own_connector(stream: SharedStream) -> None:
    """An unkeyed stream leaves its connector with no bronze rows in the rule, and
    counts as fresh data for the connector that owns the database."""
    assert (stream.database, stream.table, stream.key) in RULE_MAP, (
        f"should key {stream.database}.{stream.table} as {stream.key!r} in rule {RULE_UID}: "
        f"{stream.connector} writes it, and without the key the alert fires on each "
        "evaluation and hides a stalled sync of the database owner"
    )


def test_the_rule_keys_no_table_a_descriptor_does_not_share() -> None:
    """A stale arm takes a table away from the connector that writes it."""
    expected = {(s.database, s.table, s.key) for s in SHARED}
    assert expected >= RULE_MAP, (
        f"should drop {sorted(RULE_MAP - expected)} from rule {RULE_UID}: "
        "no descriptor writes these tables into the namespace of another connector"
    )


def _connector(root: Path, name: str, namespace: str, files: dict[str, str]) -> None:
    directory = root / "collaboration" / name
    for relative, text in {
        "descriptor.yaml": f"name: {name}\nconnection:\n  namespace: {namespace}\n",
        **files,
    }.items():
        (directory / relative).parent.mkdir(parents=True, exist_ok=True)
        (directory / relative).write_text(text, encoding="utf-8")


def test_a_cdk_connector_shares_the_streams_of_its_schemas(tmp_path: Path) -> None:
    """A CDK connector has no connector.yaml; its schema files name its streams."""
    _connector(tmp_path, "owner", "bronze_owner", {"connector.yaml": "streams:\n  - name: own\n"})
    _connector(tmp_path, "guest-cdk", "bronze_owner", {"source_guest/schemas/events.json": "{}"})
    _connector(
        tmp_path, "guest-yaml", "bronze_owner", {"connector.yaml": "streams:\n  - name: rows\n"}
    )

    assert _shared_streams(tmp_path) == [
        SharedStream("guest-cdk", "bronze_owner", "events"),
        SharedStream("guest-yaml", "bronze_owner", "rows"),
    ]


def test_a_shared_connector_with_no_stream_fails_the_guard(tmp_path: Path) -> None:
    _connector(tmp_path, "guest", "bronze_owner", {"source_guest/spec.json": "{}"})

    with pytest.raises(AssertionError, match="guest writes into bronze_owner"):
        _shared_streams(tmp_path)
