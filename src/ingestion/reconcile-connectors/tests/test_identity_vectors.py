"""The identity rules that reconcile and the connectors service both apply.

Each file in `testdata/` below is read here and by a Rust test of the
connectors service. A change to one copy of a rule fails one of the two tests:

- `source-ids.json`: the source id format (`source_ids_match_the_vectors_reconcile_shares`).
- `tenant-labels.json`: the tenant label (`tenant_labels_match_the_vectors_reconcile_shares`).
- `secret-names.json`: the name of a Secret that the API writes
  (`secret_names_match_the_vectors_reconcile_shares`).
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

import extract_secret_loop
import pytest
import tenant_id
from read_connector_schedules import valid_identity

ROOT = Path(__file__).resolve().parents[1]
EXTRACT = ROOT / "python" / "extract_secret_loop.py"
SOURCE_IDS = json.loads((ROOT / "testdata" / "source-ids.json").read_text(encoding="utf-8"))
TENANT_LABELS = json.loads((ROOT / "testdata" / "tenant-labels.json").read_text(encoding="utf-8"))
SECRET_NAMES = json.loads((ROOT / "testdata" / "secret-names.json").read_text(encoding="utf-8"))
DNS_SUBDOMAIN = re.compile(r"[a-z0-9]([-a-z0-9]*[a-z0-9])?(\.[a-z0-9]([-a-z0-9]*[a-z0-9])?)*")
LABEL_VALUE = re.compile(r"(([A-Za-z0-9][-A-Za-z0-9_.]*)?[A-Za-z0-9])?")


@pytest.mark.parametrize("vector", SOURCE_IDS, ids=[vector["case"] for vector in SOURCE_IDS])
def test_reconcile_reads_a_source_id_as_the_shared_vectors_say(vector: dict) -> None:
    assert extract_secret_loop.is_slug(vector["source_id"]) is vector["valid"]


@pytest.mark.parametrize(
    "vector", [vector for vector in SOURCE_IDS if vector["valid"]], ids=lambda vector: vector["case"]
)
def test_a_schedule_row_of_every_valid_source_id_is_read(vector: dict) -> None:
    assert valid_identity(vector["source_id"])


@pytest.mark.parametrize("vector", TENANT_LABELS, ids=[vector["case"] for vector in TENANT_LABELS])
def test_reconcile_reads_a_tenant_label_as_the_shared_vectors_say(vector: dict) -> None:
    # INVARIANT: Kubernetes stores only valid label values, and the Rust copy matches `canonical` on those alone.
    assert len(vector["label"]) <= 63 and LABEL_VALUE.fullmatch(vector["label"]), vector["label"]
    assert tenant_id.canonical(vector["label"]) == vector["tenant"]


@pytest.mark.parametrize("vector", SECRET_NAMES, ids=[vector["case"] for vector in SECRET_NAMES])
def test_reconcile_finds_the_instance_of_a_secret_by_its_labels_whatever_its_name(vector: dict) -> None:
    secret = {
        "metadata": {
            "name": vector["secret"],
            "labels": {extract_secret_loop.TENANT_LABEL: vector["tenant"]},
            "annotations": {
                extract_secret_loop.CONNECTOR_ANNOTATION: vector["connector"],
                extract_secret_loop.SOURCE_ID_ANNOTATION: vector["source_id"],
            },
        },
        "data": {},
    }

    result = subprocess.run(
        [sys.executable, str(EXTRACT)],
        input=json.dumps({"items": [secret]}),
        capture_output=True,
        text=True,
        check=True,
    )

    connector, source_id, name, _, tenant = result.stdout.rstrip("\n").split("\t")
    assert (connector, source_id, name, tenant) == (
        vector["connector"],
        vector["source_id"],
        vector["secret"],
        vector["tenant"],
    )
    assert len(name) <= 253 and DNS_SUBDOMAIN.fullmatch(name), name
