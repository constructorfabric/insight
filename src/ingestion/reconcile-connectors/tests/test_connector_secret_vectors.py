"""A connector Secret that the connectors service writes, read by reconcile.

`testdata/connector-secrets.json` holds the form an admin sends, the Secret the
service writes for it and the Airbyte config that reconcile makes from that
Secret. The Rust test `the_service_writes_the_secrets_of_the_shared_vectors`
proves that the form gives the Secret; this file proves that the Secret gives
the Airbyte config, with reconcile's own readers. A change to either side fails
one of the two tests.
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import compose_source_config
import pytest

ROOT = Path(__file__).resolve().parents[1]
PYTHON = ROOT / "python"
CONNECTORS = ROOT.parent / "connectors"
VECTORS = json.loads((ROOT / "testdata" / "connector-secrets.json").read_text(encoding="utf-8"))


def _run(script: str, payload: str, *args: str) -> str:
    result = subprocess.run(
        [sys.executable, str(PYTHON / script), *args],
        input=payload,
        capture_output=True,
        text=True,
        check=True,
    )
    return result.stdout


@pytest.mark.parametrize("vector", VECTORS, ids=[vector["case"] for vector in VECTORS])
def test_reconcile_finds_the_instance_of_a_service_written_secret(vector: dict) -> None:
    rows = _run("extract_secret_loop.py", json.dumps({"items": [vector["secret"]]}))

    connector, source_id, name, cfg_hash, tenant = rows.rstrip("\n").split("\t")
    assert (connector, source_id, name, tenant) == (
        vector["connector"],
        vector["source_id"],
        vector["secret"]["metadata"]["name"],
        vector["tenant"],
    )
    assert cfg_hash, "reconcile must apply the Secret, not skip it"


@pytest.mark.parametrize("vector", VECTORS, ids=[vector["case"] for vector in VECTORS])
def test_reconcile_gives_airbyte_the_config_of_the_shared_vector(vector: dict) -> None:
    data = _run("extract_secret_data.py", json.dumps(vector["secret"]))
    config = _run(
        "compose_source_config.py",
        data,
        "--tenant-id",
        vector["tenant"],
        "--source-id",
        vector["source_id"],
        "--connector-dir",
        str(next(CONNECTORS.glob(f"*/{vector['connector']}"))),
    )

    assert json.loads(config) == vector["airbyte_config"]


@pytest.mark.parametrize(
    ("text", "kind", "value"),
    [
        ("50", "integer", 50),
        ("-3", "integer", -3),
        ("1.5", "number", 1.5),
        ("50", "number", 50),
        ("true", "boolean", True),
        ("false", "boolean", False),
        ("1.5", "integer", "1.5"),
        ("NaN", "number", "NaN"),
        ("true", "integer", "true"),
        ("True", "boolean", "True"),
        ("example", "integer", "example"),
        ("50", "string", "50"),
        ("50", None, "50"),
    ],
)
def test_a_secret_value_takes_the_type_of_its_spec_field_only_when_it_is_one(
    text: str, kind: str | None, value: object
) -> None:
    assert compose_source_config.typed(text, kind) == value


@pytest.mark.parametrize(
    "connector_dir",
    sorted(path.parent for path in CONNECTORS.rglob("descriptor.yaml")),
    ids=lambda path: path.name,
)
def test_reconcile_reads_the_field_types_of_every_shipped_connector(connector_dir: Path) -> None:
    assert compose_source_config.spec_types(connector_dir), connector_dir
