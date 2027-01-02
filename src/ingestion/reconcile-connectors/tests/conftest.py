from __future__ import annotations

import os
import sys
from collections.abc import Iterator
from pathlib import Path
from unittest.mock import MagicMock

import pymysql
import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "python"))

KUBECTL = """#!/bin/sh
printf '%s\\n' "$*" >> '{calls}'
printf 'a test must not reach a cluster: kubectl %s\\n' "$*" >&2
exit 1
"""


@pytest.fixture(autouse=True)
def no_cluster(tmp_path_factory: pytest.TempPathFactory, monkeypatch: pytest.MonkeyPatch) -> Iterator[None]:
    """Fail a test that calls a `kubectl` it did not fake, and leave no kubeconfig for one to use."""
    directory = tmp_path_factory.mktemp("no-cluster")
    calls = directory / "calls"
    kubectl = directory / "kubectl"
    kubectl.write_text(KUBECTL.format(calls=calls), encoding="utf-8")
    kubectl.chmod(0o755)
    kubeconfig = directory / "kubeconfig"
    kubeconfig.touch()
    monkeypatch.setenv("PATH", f"{directory}{os.pathsep}{os.environ['PATH']}")
    monkeypatch.setenv("KUBECONFIG", str(kubeconfig))
    monkeypatch.delenv("KUBERNETES_SERVICE_HOST", raising=False)

    yield

    assert not calls.exists(), f"the test called the real kubectl: {calls.read_text(encoding='utf-8')}"


@pytest.fixture
def database(monkeypatch: pytest.MonkeyPatch) -> MagicMock:
    connection = MagicMock()
    connection.__enter__.return_value = connection
    cursor = connection.cursor.return_value.__enter__.return_value
    cursor.__iter__.side_effect = lambda: iter([("example", "main", 7, '["0 3 * * *"]')])
    monkeypatch.setattr(pymysql, "connect", MagicMock(return_value=connection))
    return cursor
