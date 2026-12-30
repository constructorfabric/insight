"""Run the gitops sample `compose-app-secrets.sh` against a stub kubectl."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

import yaml

GITOPS_SCRIPT = Path(__file__).resolve().parents[3] / "deploy/gitops/scripts/compose-app-secrets.sh"

STUB_KUBECTL = """#!/usr/bin/env bash
case "$*" in
  *"get sealedsecret"*) exit 1 ;;
  *"-o jsonpath="*) printf '%s' "$STUB_SECRET_VALUE" ;;
  *" get "*) exit 0 ;;
  *"create secret generic"*)
    printf 'apiVersion: v1\nkind: Secret\nmetadata:\n  name: %s\nstringData:\n' "$6"
    for arg in "$@"; do
      case "$arg" in --from-literal=*) kv="${arg#--from-literal=}"; printf "  %s: '%s'\n" "${kv%%=*}" "${kv#*=}" ;; esac
    done ;;
  *"annotate --local"*) cat ;;
  *"create -f -"*|*"replace -f -"*) { echo "---"; cat; } >> "$STUB_MANIFESTS" ;;
esac
"""

GITOPS_VALUES = {
    "mariadb": {"host": "mariadb.example", "port": 3306, "username": "insight", "database": "insight"},
    "clickhouse": {"host": "clickhouse.example", "port": 8123, "database": "insight"},
    "redis": {"host": "redis.example", "port": 6379},
    "identityResolution": {"deploy": True},
    "authenticator": {"oidc": {"defaultTenantId": "aaaaaaaa-0000-4000-8000-00000000000a"}},
    "analytics": {"aiAssist": {"credentialsSecret": "insight-ai-assist"}},
}


def run_composer(values: dict, tmp_path: Path) -> subprocess.CompletedProcess[str]:
    (tmp_path / "scripts").mkdir()
    (tmp_path / "scripts/compose-app-secrets.sh").write_text(GITOPS_SCRIPT.read_text())
    env_dir = tmp_path / "environments/contract"
    env_dir.mkdir(parents=True)
    (env_dir / "values.yaml").write_text(yaml.safe_dump(values))
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "kubectl").write_text(STUB_KUBECTL)
    (bin_dir / "kubectl").chmod(0o755)
    manifests = tmp_path / "manifests.yaml"

    return subprocess.run(
        ["bash", str(tmp_path / "scripts/compose-app-secrets.sh")],
        env={
            **os.environ,
            "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
            "ENV": "contract", "NS_APP": "synthetic", "RELEASE": "contract-test",
            "STUB_MANIFESTS": str(manifests),
            # base64 of a base64 key of 32 bytes: every secret read decodes to a usable value.
            "STUB_SECRET_VALUE": "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQT0=",
        },
        capture_output=True, text=True, timeout=60, check=False,
    )  # fmt: skip


def compose_secrets(values: dict, tmp_path: Path) -> dict[str, dict[str, str]]:
    """stringData of each Secret the script composes, by Secret name."""
    result = run_composer(values, tmp_path)
    assert result.returncode == 0, result.stderr
    manifests = tmp_path / "manifests.yaml"
    return {
        doc["metadata"]["name"]: doc.get("stringData", {})
        for doc in yaml.safe_load_all(manifests.read_text())
        if doc and doc.get("kind") == "Secret"
    }
