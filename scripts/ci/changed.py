#!/usr/bin/env python3
"""Emit the per-language CI matrix of the components a PR touches, as JSON, for
the GitHub Actions `changes` job. Sources the component↔path map and the
per-component collection params from components.py (the shared registry) — so no
globs are duplicated in YAML and there is one source of truth. Runs no tests.

Usage: python3 scripts/ci/changed.py [--all] [--compare-ref REF]
Output: {"rust": [<entry>...], "python": [...], "js": [...]}
        rust entries carry name/root/package/all_features plus lint+cover flags
        (a crate may be lint-only); python carries cov_package; js carries cover
        (the producer runs its package.json scripts from `root`).
"""

from __future__ import annotations

import argparse
import ast
import json
import subprocess
import sys
import tomllib
from collections.abc import Iterable
from pathlib import Path

from components import COMPARE_BRANCH, COMPONENTS, ROOT, component_for

# The src/backend Cargo workspace. fmt+clippy run per crate in the rust matrix,
# but linting has cross-crate reach: a change to a workspace-level Rust file
# (clippy.toml, Cargo.*) or a shared lib/plugin should re-lint EVERY backend
# crate (catches a shared change breaking a dependent), while a service change
# lints only itself. Tests follow the Cargo graph: a changed crate also tests
# every workspace crate that depends on it, and a workspace-level Rust file
# tests every backend crate. Coverage stays strictly per-changed-crate.
BACKEND_RUST_ROOT = "src/backend"
_SHARED_RUST_SUFFIXES = (".rs", ".toml", ".lock")
_SHARED_BACKEND_DIRS = ("src/backend/libs/", "src/backend/plugins/")
_DEPENDENCY_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")

# CI files and shared fixtures that no component owns. A change to one of them runs the listed
# components, so each producer job that uses the file runs once and exercises
# it. Each language has a probe that produces coverage, so the gate's report
# handling runs too.
_CI_PROBES_EVERY_LANG = ("insight-print-config", "sonarqube", "frontend")
CI_FILE_PROBES = {
    # The rust job wires sccache and the download cache through this action.
    ".github/actions/ci-cache": ("insight-print-config",),
    # Probes that together enter every conditional step of the producer jobs:
    # analytics is the only covered crate with a database and enters the migrate,
    # live_test and include_ignored steps, identity-resolution enters the uncovered
    # test step with a database, ingestion-scripts is the only Python job with a ClickHouse.
    ".github/workflows/ci.yml": (*_CI_PROBES_EVERY_LANG, "analytics", "identity-resolution", "ingestion-scripts"),
    "scripts/ci": _CI_PROBES_EVERY_LANG,
    # The rust and python jobs start their live ClickHouse with this script.
    ".github/workflows/scripts/start-clickhouse.sh": ("insight-clickhouse", "ingestion-scripts"),
    "tests/fixtures/connector-schedule-refusals.json": ("connectors", "frontend"),
    "tests/fixtures/connector-shown-states.json": ("connectors",),
}


REGISTRY_PATH = "scripts/ci/components.py"


def _literal_components(source: str) -> list[dict]:
    """COMPONENTS from registry source, read as literals: a name bound to a
    module-level literal (CONNECTOR_RESOURCE_FIXTURE) is substituted, and no
    code runs."""
    consts: dict[str, object] = {}

    class Inline(ast.NodeTransformer):
        def visit_Name(self, node: ast.Name) -> ast.AST:
            return ast.Constant(consts[node.id]) if node.id in consts else node

    for node in ast.parse(source).body:
        if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
            if node.targets[0].id == "COMPONENTS":
                return ast.literal_eval(Inline().visit(node.value))
            try:
                consts[node.targets[0].id] = ast.literal_eval(node.value)
            except ValueError:
                pass  # not a literal (ROOT); COMPONENTS does not use it
    raise ValueError("no COMPONENTS in the registry")


def registry_changes(compare_branch: str, components: list[dict]) -> set[str]:
    """Names of the registry entries that are new or differ from the registry at
    the merge-base with compare_branch: a changed entry changes that component's
    job, so the job must run."""
    base = subprocess.run(
        ["git", "merge-base", compare_branch, "HEAD"], cwd=ROOT, capture_output=True, text=True, check=True
    ).stdout.strip()
    shown = subprocess.run(
        ["git", "show", f"{base}:{REGISTRY_PATH}"], cwd=ROOT, capture_output=True, text=True, check=False
    )
    if shown.returncode != 0:  # no registry at the base: every entry is new
        return {c["name"] for c in components}
    before = {c["name"]: c for c in _literal_components(shown.stdout)}
    return {c["name"] for c in components if before.get(c["name"]) != c}


def _load_toml(path: Path) -> dict:
    with path.open("rb") as manifest:
        return tomllib.load(manifest)


def _package_name(key: str, spec: object, workspace_dependencies: dict) -> str:
    """The package a dependency entry names. A `workspace = true` entry takes its
    `package` rename from `[workspace.dependencies]` of the root manifest."""
    if isinstance(spec, dict) and spec.get("workspace"):
        spec = workspace_dependencies.get(key, {})
    return spec.get("package", key) if isinstance(spec, dict) else key


def _manifest_dependencies(manifest: dict, workspace_dependencies: dict) -> set[str]:
    """Package names of every dependency a Cargo manifest declares, in any
    dependency table, including `[target.*]` ones."""
    tables = [manifest.get(kind, {}) for kind in _DEPENDENCY_TABLES]
    for target in manifest.get("target", {}).values():
        tables.extend(target.get(kind, {}) for kind in _DEPENDENCY_TABLES)

    names: set[str] = set()
    for table in tables:
        for key, spec in table.items():
            names.add(_package_name(key, spec, workspace_dependencies))
    return names


def backend_reverse_dependencies() -> dict[str, set[str]]:
    """Cargo package -> the backend workspace members that depend on it directly."""
    workspace_root = ROOT / BACKEND_RUST_ROOT
    workspace = _load_toml(workspace_root / "Cargo.toml")["workspace"]
    workspace_dependencies = workspace.get("dependencies", {})
    dependents: dict[str, set[str]] = {}
    for member in workspace["members"]:
        manifest = _load_toml(workspace_root / member / "Cargo.toml")
        for dependency in _manifest_dependencies(manifest, workspace_dependencies):
            dependents.setdefault(dependency, set()).add(manifest["package"]["name"])
    return dependents


def transitive_dependents(packages: Iterable[str], reverse: dict[str, set[str]]) -> set[str]:
    """Every package that depends on one of `packages`, directly or through others."""
    found: set[str] = set()
    pending = list(packages)
    while pending:
        for dependent in reverse.get(pending.pop(), set()) - found:
            found.add(dependent)
            pending.append(dependent)
    return found


def ci_file_probes(path: str) -> tuple[str, ...]:
    """The probe components for a CI file (prefix match), or ()."""
    for prefix, probes in CI_FILE_PROBES.items():
        if path == prefix or path.startswith(prefix + "/"):
            return probes
    return ()


def _matrix_entry(comp: dict, *, lint: bool = False, cover: bool = True, test: bool = False) -> dict:
    """The fields a producer CI job needs for one component. Rust entries also
    carry lint/cover/test flags (a rust crate may appear lint-only; a changed
    crate with cover=false still runs plain `cargo test`)."""
    entry = {"name": comp["name"], "root": comp["root"]}
    if comp["lang"] == "rust":
        entry["package"] = comp.get("package", comp["name"])
        entry["all_features"] = comp.get("all_features", True)
        entry["lint"] = lint
        entry["cover"] = cover
        entry["test"] = test
        entry["clippy"] = comp.get("clippy", True)  # False ⇒ fmt-only (see #1512)
        entry["live_db"] = comp.get("live_db", False)  # DB-backed live_tests (see #1564)
        entry["live_ch"] = comp.get("live_ch", False)  # ClickHouse-backed live_tests (see #1564)
        entry["live_test"] = comp.get("live_test", "")  # optional executable integration-test script
        # True ⇒ the no-coverage test step passes `--include-ignored`: the crate
        # keeps its live MariaDB/Redis suites #[ignore]d so a plain local
        # `cargo test` stays offline.
        entry["include_ignored"] = comp.get("include_ignored", False)
        # MariaDB database the CI provisions for live_db entries (defaults to
        # the component name — analytics owns `analytics`, identity-resolution
        # owns `identity`).
        entry["live_db_name"] = comp.get("live_db_name", comp["name"])
        # More databases the job creates beside live_db_name, space-separated.
        entry["live_db_extra"] = " ".join(comp.get("live_db_extra", ()))
        # A script that applies the migrations up front instead of `cargo run -p <package> -- migrate`,
        # for a library crate whose migrations a host binary runs.
        entry["migrate"] = comp.get("migrate", "")
        # Exclude dependency-crate files from this component's coverage report so
        # a service never counts a library it merely links (each lib self-reports).
        entry["cover_ignore_regex"] = comp.get("cover_ignore_regex", "")
    elif comp["lang"] == "js":
        # The gate's --require set selects on cover, so omitting it would let a
        # producer that emitted an unusable report pass as "not changed".
        entry["cover"] = comp.get("cover", True)
    elif comp["lang"] == "python":
        entry["cov_package"] = comp.get("cov_package", "")
        entry["pytest_args"] = comp.get("pytest_args", "")
        # False ⇒ tests run and the report is still uploaded (it may merge into
        # another component's coverage), but the gate must not require this
        # component to have measured lines of its own (connector-mock-tests).
        entry["cover"] = comp.get("cover", True)
        # False ⇒ plain pytest: no report is produced or uploaded at all, so a
        # suite below the overall minimum still gates on test results (insight-seed).
        entry["collect"] = comp.get("collect", True)
        # True ⇒ the job starts a throwaway ClickHouse at the pinned version and
        # exports its address to the suite (ingestion-scripts' tenant migration).
        entry["live_ch"] = comp.get("live_ch", False)
        # Runner size: "small" (a pod) unless the component says otherwise; the
        # job's runs-on turns it into the insight-<runner> label.
        entry["runner"] = comp.get("runner", "small")
    return entry


def changed_components(compare_branch: str, components: list[dict]) -> dict[str, list]:
    """Map the diff (vs the merge-base with compare_branch) to changed components,
    grouped by language, as rich CI-matrix entries. CI runs one job per entry;
    coverage is strictly per-changed-crate, while a shared backend Rust change
    fans lint out to every backend crate and tests out to the crate's dependents."""
    out = subprocess.run(
        ["git", "diff", "--name-only", f"{compare_branch}...HEAD"], cwd=ROOT, capture_output=True, text=True, check=True
    ).stdout
    by_name = {c["name"]: c for c in components}
    changed: set[str] = set()
    fanout_lint = False  # a shared-config / lib / plugin change re-lints all backend crates
    workspace_changed = False  # a workspace-level Rust file changed: test every backend crate
    probes: set[str] = set()  # CI_FILE_PROBES hits; they do not co-trigger dependents
    changed_crates: set[str] = set()  # components with a changed file under src/backend
    for line in out.splitlines():
        path = line.strip()
        if not path:
            continue
        name = component_for(path, components)
        if name:
            changed.add(name)
            comp = by_name[name]
            if path.startswith(BACKEND_RUST_ROOT + "/"):
                changed_crates.add(name)
            if (
                comp["lang"] == "rust"
                and comp.get("root") == BACKEND_RUST_ROOT
                and path.startswith(_SHARED_BACKEND_DIRS)
            ):
                fanout_lint = True  # a shared lib/plugin changed → re-lint dependents
        elif path.startswith(BACKEND_RUST_ROOT + "/") and path.endswith(_SHARED_RUST_SUFFIXES):
            fanout_lint = True  # workspace-level Rust file (clippy.toml, Cargo.*, …)
            workspace_changed = True
        else:
            probes.update(ci_file_probes(path))
            if path == REGISTRY_PATH:
                probes.update(registry_changes(compare_branch, components))

    # Registry-declared co-triggering: a component with `triggered_by` joins the
    # matrix whenever any of the named components changed (e.g. the connector
    # mock suites re-run on a harness change and vice versa). Evaluated against
    # a snapshot so the result is independent of registry order.
    directly_changed = frozenset(changed)
    for comp in components:
        if any(t in directly_changed for t in comp.get("triggered_by", ())):
            changed.add(comp["name"])
    changed |= probes

    changed_packages = [
        c.get("package", c["name"])
        for c in components
        if c["name"] in changed_crates and c["lang"] == "rust" and c.get("root") == BACKEND_RUST_ROOT
    ]
    dependents = transitive_dependents(changed_packages, backend_reverse_dependencies()) if changed_packages else set()

    result: dict[str, list] = {lang: [] for lang in ("rust", "python", "js")}
    for comp in components:  # registry order → deterministic matrix
        name, lang = comp["name"], comp["lang"]
        if lang == "rust":
            is_backend = comp.get("root") == BACKEND_RUST_ROOT
            # cover=False in the registry ⇒ plain tests + lint still run on
            # change, but no Cobertura is produced or gated (authenticator — no
            # in-process tests yet; 0% would hard-fail the overall gate).
            cover = name in changed and comp.get("cover", True)
            is_dependent = is_backend and comp.get("package", name) in dependents
            lint = name in changed or is_dependent or (fanout_lint and is_backend)
            test = name in changed or is_dependent or (workspace_changed and is_backend)
            if lint or cover:
                result["rust"].append(_matrix_entry(comp, lint=lint, cover=cover, test=test))
        elif name in changed:  # python / js: in the matrix iff changed
            result[lang].append(_matrix_entry(comp))
    return result


def all_components(components: list[dict]) -> dict[str, list]:
    """Emit EVERY component as a matrix entry (rust = lint+cover) — for a manual
    full/baseline run (workflow_dispatch with full=true), independent of the diff."""
    result: dict[str, list] = {lang: [] for lang in ("rust", "python", "js")}
    for comp in components:
        if comp["lang"] == "rust":
            result["rust"].append(_matrix_entry(comp, lint=True, cover=comp.get("cover", True), test=True))
        else:
            result[comp["lang"]].append(_matrix_entry(comp))
    return result


def main() -> int:
    ap = argparse.ArgumentParser(description="Emit the CI component matrix as JSON.")
    ap.add_argument("--all", action="store_true", help="emit ALL components, ignoring the diff (manual full run)")
    ap.add_argument(
        "--compare-ref", default=COMPARE_BRANCH, help="compare HEAD with the merge-base of REF (default: origin/main)"
    )
    args = ap.parse_args()
    matrix = all_components(COMPONENTS) if args.all else changed_components(args.compare_ref, COMPONENTS)
    print(json.dumps(matrix))  # noqa: T201  — this IS the script's CI output
    return 0


if __name__ == "__main__":
    sys.exit(main())
