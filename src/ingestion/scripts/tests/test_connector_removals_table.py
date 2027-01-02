"""`create-databases.sh` creates the table of connector removals.

It is the one script that runs before an upgrade. Every silver union reads the table,
and a transform of the new release can run before the migrations of the deploy do.
"""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parents[1]
TABLE = "CREATE TABLE IF NOT EXISTS ingestion_history.connector_removals"

#: Logs each statement and each provisioning script, and answers the topology probes of a healthy server.
STUBS = """
_ch_http_query() {
  local sql
  sql="$(cat)"
  printf '%s\\n' "${sql}" >> "${LOG}"
  case "${sql}" in
    *__tenant_*) ;;
    *clusterAllReplicas*system.tables* | *engine_full* | *system.databases*) printf '\\n' ;;
    *system.macros*) printf '2\\n' ;;
    *system.zookeeper*"/replicas"*) printf '0\\n' ;;
    *) printf '1\\n' ;;
  esac
}
bash() { printf 'provision %s\\n' "$(basename "$1")" >> "${LOG}"; }
"""


@pytest.mark.parametrize(
    ("cluster_mode", "engine"),
    [("false", "ENGINE = ReplacingMergeTree(_version)"), ("true", "ENGINE = ReplicatedReplacingMergeTree(_version)")],
    ids=["standalone", "cluster"],
)
def test_the_table_stands_before_the_upgrade_with_the_engine_of_the_topology(
    tmp_path: Path, cluster_mode: str, engine: str
) -> None:
    log = tmp_path / "log"
    bash = shutil.which("bash")
    assert bash
    script = (
        f'set -euo pipefail\nsource "{SCRIPTS}/lib/ch-topology.sh"\n{STUBS}\nsource "{SCRIPTS}/create-databases.sh"'
    )

    result = subprocess.run(
        [bash, "-c", script],
        env={
            "PATH": os.environ["PATH"],
            "LOG": str(log),
            "CLICKHOUSE_URL": "http://127.0.0.1:1",
            "CLICKHOUSE_USER": "example",
            "CLICKHOUSE_PASSWORD": "example",
            "CLICKHOUSE_DATABASE": "insight",
            "CLICKHOUSE_CLUSTER_MODE": cluster_mode,
            "CLICKHOUSE_CLUSTER_NAME": "example_cluster",
        },
        capture_output=True,
        text=True,
        check=False,
    )

    assert result.returncode == 0, result.stderr
    sent = log.read_text()
    assert engine in sent[sent.index(TABLE) :]
    assert sent.index("CREATE DATABASE IF NOT EXISTS `ingestion_history`") < sent.index(TABLE) < sent.index("provision")
