"""In-process dbt runner: one long-lived runner, parse warmed once, build per test.

Uses dbt's programmatic entrypoint (`dbtRunner`) rather than shelling out to the
`dbt` CLI per build. A single runner is reused across the session, so every build
skips the interpreter cold-start and dbt/adapter import — the dominant cost of a
subprocess-per-build. Each build still runs its own parse, but `setup()` warms
dbt's partial-parse cache so those re-parses are cheap and, critically, every
build compiles from a fresh manifest — ephemeral models inject their CTEs anew
each time (dbt's ephemeral-CTE injection is a one-shot, in-place mutation, so a
shared/copied manifest drops a reused ephemeral model's CTE from a later build).

The profile is generated per instance rather than editing the project's own
`src/ingestion/dbt/profiles.yml`: dbt reads it from `--profiles-dir`, and the
instance it points at is the one the rest of the run seeds and asserts against.
"""

from __future__ import annotations

import json
import logging
import os
import shutil
import sys
from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Any

import yaml

# dbt cannot share an environment with mypy — see the `datapath` dependency group.
from dbt.cli.main import dbtRunner  # type: ignore[import-not-found]

from insight_datapath import clickhouse as ch
from insight_datapath.instance import InstanceConfig

# The deploy's own profile writer, so this harness connects the way a deployment
# does. It ships as a top-level module in the toolbox image, not as a package.
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "src/ingestion/scripts"))

from dbt_profiles import Connection, build_profile  # type: ignore[import-not-found]

LOG = logging.getLogger("datapath.dbt")

# Where a model that configures no `schema` materializes. It is deliberately not
# `staging` or `silver`: such a model would land among the relations a spec's reset
# clears and be emptied under it.
PROFILE_SCHEMA = "default"

# INVARIANT: every model these threads run at once shares the stand's
# CLICKHOUSE_MEM_LIMIT. Lower the count when a build fails with MEMORY_LIMIT_EXCEEDED.
THREADS_ENV = "INSIGHT_DATAPATH_DBT_THREADS"
DEFAULT_THREADS = 1


def dbt_threads(environ: Mapping[str, str] | None = None) -> int:
    env = os.environ if environ is None else environ
    raw = (env.get(THREADS_ENV) or "").strip()
    if not raw:
        return DEFAULT_THREADS
    try:
        threads = int(raw)
    except ValueError as exc:
        raise DbtError(f"{THREADS_ENV}={raw!r} is not a whole number") from exc
    if threads < 1:
        raise DbtError(f"{THREADS_ENV}={raw!r} must be 1 or more")
    return threads


class DbtError(RuntimeError):
    pass


class DbtRunner:
    """Session-scoped in-process dbt runner."""

    def __init__(self, cfg: InstanceConfig, *, project_dir: Path, target_dir: Path) -> None:
        self.cfg = cfg
        self.dbt_project_dir = project_dir
        self.target_dir = target_dir
        self.profiles_dir = target_dir / "profiles"
        self._runner: dbtRunner | None = None

    def setup(self) -> None:
        """One-time per session: write test profiles.yml + warm the parse cache."""
        self._write_profiles()
        self._runner = dbtRunner()
        self._parse()

    def build_closure(self) -> None:
        """Materialize every non-gold model once, over empty bronze.

        Relation existence becomes a session constant, so `union_by_tag`'s
        compile-time `adapter.get_relation` probe answers the same whatever ran
        before it. Without this a spec builds only its own slice, and a data test
        pulled in by indirect selection can reference an ephemeral model reading
        staging relations no spec ever created — which is a hard error, not a
        skip.

        `run`, not `build`: over empty bronze a uniqueness or completeness test
        has nothing to assert and several fail outright. Per-spec builds still
        use `build` on their own selection, so no model loses test coverage; it
        simply is not tested twice, once meaninglessly.
        """
        if self._runner is None:
            raise DbtError("dbt_runner.setup() must be called before build_closure()")
        LOG.info("dbt run --exclude tag:gold (closure build)")
        res = self._runner.invoke(
            [
                "run",
                "--exclude",
                "tag:gold",
                *self._base_flags(),
                *self._warm_parse_flags(),
            ]
        )
        if not res.success:
            raise DbtError(self._failure_message("closure build failed", res.exception))
        self._require_parsed_models("closure build")

    def build(
        self,
        selector: str,
        *,
        exclude: str | None = None,
        dbt_vars: dict[str, str] | None = None,
    ) -> None:
        """Build the selected models via the in-process runner.

        Reuses the session runner (no interpreter cold-start), and dbt's
        partial-parse cache — warmed in `setup()` — keeps this build's parse
        cheap, unless it sets vars. Each build parses fresh so ephemeral models
        inject their CTEs correctly. Raises DbtError on failure, with the failing
        model + compiled SQL excerpt from `run_results.json` surfaced in the
        message, and when the parse found no model.
        """
        if self._runner is None:
            raise DbtError("dbt_runner.setup() must be called before build()")
        LOG.info("dbt build --select %s%s", selector, f" --exclude {exclude}" if exclude else "")
        # WORKAROUND: dbt ignores its parse cache when the vars change, and the warm
        # flag without that cache finds zero models.
        try:
            res = self._runner.invoke(
                [
                    "build",
                    "--select",
                    selector,
                    *(["--exclude", exclude] if exclude else []),
                    *(["--vars", json.dumps(dbt_vars)] if dbt_vars else []),
                    *self._base_flags(),
                    *([] if dbt_vars else self._warm_parse_flags()),
                    "--defer",
                    "--state",
                    str(self.target_dir),
                ]
            )
        finally:
            if dbt_vars:
                self._partial_parse_cache().unlink(missing_ok=True)
        if not res.success:
            raise DbtError(
                self._failure_message(f"dbt build failed for selector {selector!r}", res.exception)
            )
        self._require_parsed_models(f"dbt build for selector {selector!r}")

    def run(self, selector: str, *, full_refresh: bool = False) -> None:
        if self._runner is None:
            raise DbtError("dbt_runner.setup() must be called before run()")
        LOG.info("dbt run --select %s%s", selector, " --full-refresh" if full_refresh else "")
        res = self._runner.invoke(
            [
                "run",
                "--select",
                selector,
                *(["--full-refresh"] if full_refresh else []),
                *self._base_flags(),
                *self._warm_parse_flags(),
                "--defer",
                "--state",
                str(self.target_dir),
            ]
        )
        if not res.success:
            raise DbtError(
                self._failure_message(f"dbt run failed for selector {selector!r}", res.exception)
            )
        self._require_parsed_models(f"dbt run for selector {selector!r}")

    def compile(self, selector: str) -> dict[str, dict[str, Any]]:
        """Compile the selected nodes over the relations present now, by unique id."""
        if self._runner is None:
            raise DbtError("dbt_runner.setup() must be called before compile()")
        LOG.info("dbt compile --select %s", selector)
        res = self._runner.invoke(
            ["compile", "--select", selector, *self._base_flags(), *self._warm_parse_flags()]
        )
        if not res.success:
            raise DbtError(
                self._failure_message(
                    f"dbt compile failed for selector {selector!r}", res.exception
                )
            )
        self._require_parsed_models(f"dbt compile for selector {selector!r}")
        return {r.node.unique_id: r.node.to_dict() for r in res.result.results}

    def derive_selectors(self, tables: set[tuple[str, str]]) -> tuple[list[str], list[str]]:
        """From the seeded bronze tables, find the dbt models to build.

        Returns (staging_models, silver_class_models). A staging model is any model
        whose `source(...)` is one of the seeded bronze tables; the silver targets
        are read off each staging model's `silver:<class>` tag. The caller builds
        `+<staging>` first, then the silver
        class models.
        """
        manifest_path = self.target_dir / "manifest.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        wanted = {f".{schema}.{table}" for schema, table in tables}
        wanted_sources = {
            source_id
            for source_id, source in manifest.get("sources", {}).items()
            if (source.get("schema"), source.get("identifier") or source.get("name")) in tables
        }
        existing_tables = set(
            ch.query(
                # config tables are created by dbt's own on-run-start hook, so a
                # staging model reading one must stay selected even when the spec
                # seeds no config rows.
                self.cfg,
                "SELECT database, name FROM system.tables"
                " WHERE database LIKE 'bronze_%' OR database = 'config'",
            )
        )
        available_sources = {
            source_id
            for source_id, source in manifest.get("sources", {}).items()
            if (source.get("schema"), source.get("identifier") or source.get("name"))
            in existing_tables | tables
        }
        nodes = manifest.get("nodes", {})
        children: dict[str, set[str]] = {}
        for node_id, node in nodes.items():
            for dependency in node.get("depends_on", {}).get("nodes", []):
                children.setdefault(dependency, set()).add(node_id)

        direct: set[str] = set()
        for node_id, node in nodes.items():
            if node.get("resource_type") != "model":
                continue
            deps = node.get("depends_on", {}).get("nodes", [])
            source_deps = {dependency for dependency in deps if dependency.startswith("source.")}
            matched_sources = {
                dependency
                for dependency in source_deps
                if dependency in wanted_sources
                or any(dependency.endswith(suffix) for suffix in wanted)
            }
            if matched_sources and source_deps <= available_sources:
                direct.add(node_id)

        staging_ids = set(direct)
        pending = list(direct)
        while pending:
            parent = pending.pop()
            for child in children.get(parent, set()):
                node = nodes.get(child, {})
                if node.get("resource_type") != "model":
                    continue
                if node.get("config", {}).get("schema") != "staging":
                    continue
                if child not in staging_ids:
                    staging_ids.add(child)
                    pending.append(child)

        staging: list[str] = []
        silver: set[str] = set()
        for node_id in staging_ids:
            node = nodes[node_id]
            staging.append(node["name"])
            for tag in node.get("tags", []):
                if tag.startswith("silver:"):
                    silver.add(tag.split(":", 1)[1])
        return sorted(set(staging)), sorted(silver)

    def materialized_relations(self, models: Sequence[str]) -> list[tuple[str, str]]:
        """`(schema, identifier)` that each named model materializes into.

        Read off the manifest rather than assumed by the caller, so a model
        configuring its own schema (`silver`, `identity`) is reported under the
        schema dbt actually writes to. Views and ephemeral models resolve to
        nothing: they hold no rows of their own.

        Raises rather than returning a short list. A caller feeds this the models
        it is about to build so their relations can be truncated afterwards, and
        a name that quietly resolved to nothing would leave those rows in place
        for the next test to read — the failure this exists to prevent.
        """
        manifest = json.loads((self.target_dir / "manifest.json").read_text(encoding="utf-8"))
        wanted = set(models)
        by_name = {
            node["name"]: node
            for node in manifest.get("nodes", {}).values()
            if node.get("resource_type") == "model" and node.get("name") in wanted
        }
        unknown = sorted(wanted - set(by_name))
        if unknown:
            raise DbtError(
                f"no dbt model is named {unknown} — the manifest knows nothing to build or truncate"
            )

        out: set[tuple[str, str]] = set()
        for name, node in by_name.items():
            if node.get("config", {}).get("materialized") in ("ephemeral", "view"):
                continue
            schema = node.get("schema")
            identifier = node.get("alias") or name
            if not schema:
                raise DbtError(f"model {name} resolved no target schema in the manifest")
            out.add((schema, identifier))
        return sorted(out)

    def _warm_parse_flags(self) -> list[str]:
        """Skip the project file walk when the parse cache can supply the file set.

        dbt walks every `model-paths` entry without pruning, and one of them holds a
        connector's virtualenv, so the walk costs more than the build it precedes.
        Without the cache the flag makes dbt find zero models and report success,
        so it is only ever passed alongside one.
        """
        return ["--no-partial-parse-file-diff"] if self._partial_parse_cache().exists() else []

    def _partial_parse_cache(self) -> Path:
        return self.target_dir / "partial_parse.msgpack"

    def _require_parsed_models(self, invocation: str) -> None:
        """dbt reports success for a parse that found no model, and selects nothing."""
        manifest = json.loads((self.target_dir / "manifest.json").read_text(encoding="utf-8"))
        nodes = manifest.get("nodes", {}).values()
        if not any(node.get("resource_type") == "model" for node in nodes):
            raise DbtError(f"{invocation}: the dbt parse found no model, so nothing ran")

    def _base_flags(self) -> list[str]:
        """Flags shared by every invocation: which project, profile, target.

        `--project-dir` is required because the in-process runner inherits the
        pytest process's cwd, not the dbt project dir a subprocess
        would `cd` into.
        """
        return [
            "--no-send-anonymous-usage-stats",
            "--profiles-dir",
            str(self.profiles_dir),
            "--project-dir",
            str(self.dbt_project_dir),
            "--target",
            "test",
            "--target-path",
            str(self.target_dir),
        ]

    def _write_profiles(self) -> None:
        self.profiles_dir.mkdir(parents=True, exist_ok=True)
        profiles = build_profile(
            "test",
            # Derive from session config — `127.0.0.1` only works in host mode;
            # in docker mode the runner reaches ClickHouse at the compose
            # service name (`clickhouse`).
            Connection(
                host=self.cfg.ch_host,
                port=self.cfg.ch_http_port,
                user=self.cfg.ch_user,
                password=self.cfg.ch_password,
                schema=PROFILE_SCHEMA,
            ),
            correlated_subqueries=True,
            threads=dbt_threads(),
        )
        (self.profiles_dir / "profiles.yml").write_text(yaml.safe_dump(profiles))
        LOG.debug("wrote test profiles.yml to %s", self.profiles_dir)

    def _parse(self) -> None:
        """Parse once at session start to warm dbt's partial-parse cache.

        Validates the project up front (fail fast) and writes both
        target/manifest.json — which `build --defer --state` reads to resolve
        unselected upstream refs — and target/partial_parse.msgpack, so each
        per-test build's parse is an incremental no-op rather than a full parse.
        """
        if self._runner is None:
            raise DbtError("dbt_runner.setup() must create the runner before _parse()")
        LOG.info("dbt parse (one-time, in-process)")
        res = self._runner.invoke(["parse", *self._base_flags()])
        if not res.success:
            raise DbtError(f"dbt parse failed: {res.exception!r}")
        manifest = self.target_dir / "manifest.json"
        if not manifest.exists():
            raise DbtError(f"dbt parse did not produce {manifest}")
        self._require_parsed_models("dbt parse")

    def _failure_message(self, prefix: str, exception: object) -> str:
        """Compose a DbtError message from run_results.json.

        Every failed node id (models AND tests) goes on the FIRST line —
        pytest's short summary keeps only that line, so a multi-line list
        below the fold reads as an empty failure.
        """
        failed = self._extract_failed_nodes()
        if not failed:
            return f"{prefix}: no failed nodes in run_results.json; exception: {exception!r}"
        names = ", ".join(node for node, _ in failed)
        details = "\n".join(f"  - {node}: {message}" for node, message in failed)
        return f"{prefix}: {names}\n{details}\nexception: {exception!r}"

    def _extract_failed_nodes(self) -> list[tuple[str, str]]:
        """(unique_id, message) for every non-passing node in run_results.json."""
        run_results = self.target_dir / "run_results.json"
        if not run_results.exists():
            return [("(no run_results.json)", "")]
        try:
            data = json.loads(run_results.read_text(encoding="utf-8"))
        except Exception as e:
            return [("(unparsable run_results.json)", str(e))]
        return [
            (r.get("unique_id", "?"), str(r.get("message") or r.get("status")))
            for r in data.get("results", [])
            if r.get("status") not in (None, "success", "pass")
        ]

    def cleanup(self) -> None:
        """Remove generated profiles + target. Called by session teardown."""
        if self.target_dir.exists():
            shutil.rmtree(self.target_dir, ignore_errors=True)
