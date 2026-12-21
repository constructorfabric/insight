"""A connector Secret that the connectors service writes, read by reconcile.

`testdata/connector-secrets.json` holds the form an admin sends, the Secret the
service writes for it and the Airbyte config that reconcile makes from that
Secret. The Rust test `the_service_writes_the_secrets_of_the_shared_vectors`
proves that the form gives the Secret; this file proves that the Secret gives
the Airbyte config, with reconcile's own readers. A change to either side fails
one of the two tests. A vector with no `fields` is a Secret that an operator
wrote. The Rust test `the_service_lists_the_instance_of_each_shared_vector`
proves that the service finds the same instance in each Secret as reconcile.
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
REPO = ROOT.parents[2]
PYTHON = ROOT / "python"
VECTORS = json.loads((ROOT / "testdata" / "connector-secrets.json").read_text(encoding="utf-8"))


# INVARIANT: compare this text, not the values. In Python, `1 == True` and `636 == 636.0`.
def _canonical(value: object) -> str:
    return json.dumps(value, sort_keys=True)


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
    spec = ["--spec-file", str(REPO / vector["spec"])] if "spec" in vector else []
    config = _run(
        "compose_source_config.py",
        data,
        "--tenant-id",
        vector["tenant"],
        "--source-id",
        vector["source_id"],
        *spec,
    )

    assert _canonical(json.loads(config)) == _canonical(vector["airbyte_config"])
