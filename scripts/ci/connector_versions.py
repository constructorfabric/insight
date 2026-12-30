#!/usr/bin/env python3
"""Fail when a changed connector.yaml keeps the version of its descriptor.yaml.

Reconcile publishes the connector.yaml of a declarative connector only when the
descriptor `version` changes. Without a new version, Airbyte keeps the old one.
An edit that changes only comments or layout needs no new version. A connector
with an image has no connector.yaml, and the build-images workflow increases its
version.

Usage: python3 scripts/ci/connector_versions.py [--repo-root DIR] [--compare-ref REF]
Exit:  0 clean, 1 when a connector needs a new version.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

import yaml

MANIFESTS = "src/ingestion/connectors/*/*/connector.yaml"


def _git(root: Path, *args: str) -> str:
    return subprocess.run(["git", *args], cwd=root, capture_output=True, text=True, check=True).stdout


def _published(manifest: str) -> str:
    return json.dumps(yaml.safe_load(manifest), sort_keys=True, default=str)


def _version(descriptor: str) -> str:
    return str(yaml.safe_load(descriptor)["version"])


def problems(root: Path, compare_ref: str) -> list[str]:
    base = _git(root, "merge-base", compare_ref, "HEAD").strip()
    changed = _git(root, "diff", "--name-only", "--no-renames", "--diff-filter=M", base, "HEAD", "--", MANIFESTS)

    found = []
    for manifest in changed.splitlines():
        if _published(_git(root, "show", f"{base}:{manifest}")) == _published(_git(root, "show", f"HEAD:{manifest}")):
            continue
        directory = Path(manifest).parent
        descriptor = (directory / "descriptor.yaml").as_posix()
        version = _version(_git(root, "show", f"HEAD:{descriptor}"))
        if version == _version(_git(root, "show", f"{base}:{descriptor}")):
            found.append(
                f"{directory.name}: connector.yaml changed, but the version in {descriptor} is still {version}. "
                "Increase it. Reconcile publishes a changed connector.yaml only for a new version."
            )
    return found


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Check that a changed connector.yaml has a new version.")
    parser.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument("--compare-ref", default="origin/main")
    args = parser.parse_args(argv)

    found = problems(args.repo_root, args.compare_ref)
    sys.stderr.writelines(f"::error::{problem}\n" for problem in found)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
