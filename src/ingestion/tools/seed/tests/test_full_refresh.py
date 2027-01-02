"""Tests for the seed's `--full-refresh` of the incremental identity feeders.

The defect these protect against is silent, which is why it needs a test rather
than a reviewer's attention. A seed REPLACES the org, but two models it depends
on are incremental — `bamboohr__employees_snapshot` appends, and
`identity_inputs` admits only rows past the current max `_version`. Seed a stand
with a roster whose people are NEW to it and nothing errors anywhere: bronze
holds the new people, the feeders keep describing the previous accounts,
persons-seed resolves that stale set, and gold goes on serving the old org.

Two halves are asserted here:
  * the silver step asks for a full refresh (the fix), and
  * the `gold` subcommand does not — it rebuilds serving tables over an
    unchanged silver, and its incremental models must keep their boundary.

Run against the installed package (see the README's develop section):

    uv run --extra dev pytest tests
"""

from __future__ import annotations

import subprocess
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import pytest

from insight_seed import config, silver
from insight_seed.generators import snapshots
from insight_seed.profiles import TENANT_OTHER

_SCRIPTS = Path(__file__).resolve().parents[3] / "scripts"
_MIGRATIONS = _SCRIPTS / "apply-ch-migrations.sh"
_BUILD_GOLD = _SCRIPTS / "build-gold.sh"

_STUB_SCRIPT_ENV = {"CLICKHOUSE_URL": "http://clickhouse.nonpresent:8123"}
_STUB_TENANT = "00000000-0000-4000-8000-000000000001"

ScriptRun = tuple[list[str], dict[str, str]]


class _StubClient:
    """Stands in for the ClickHouse client `silver.run` opens and closes."""

    server_version = "0.0.0-stub"

    def command(self, sql: str, **_: Any) -> int:
        """A fresh stand: no table a probe asks about exists yet."""
        return 0

    def close(self) -> None:
        pass


@pytest.fixture
def script_runs(monkeypatch: pytest.MonkeyPatch) -> list[ScriptRun]:
    """argv and env of every shell script the module would have run."""
    runs: list[ScriptRun] = []

    def record(argv: list[str], **kwargs: Any) -> None:
        runs.append((list(argv), dict(kwargs["env"])))

    # Swap the module's handle, not stdlib's: the real subprocess.run stays
    # available to everything else running in this session.
    monkeypatch.setattr(silver, "subprocess", SimpleNamespace(run=record))
    monkeypatch.setattr(silver, "_script_env", lambda: dict(_STUB_SCRIPT_ENV))
    return runs


@pytest.fixture
def refresh_requests(monkeypatch: pytest.MonkeyPatch) -> list[dict[str, Any]]:
    """What each seed step asks `build_gold` for, without running it."""
    requests: list[dict[str, Any]] = []

    def record(**kwargs: Any) -> None:
        requests.append(kwargs)

    monkeypatch.setattr(silver, "apply_ch_migrations", lambda: None)
    monkeypatch.setattr(silver, "build_gold", record)
    monkeypatch.setattr(silver, "prune_seeded_snapshots", lambda client, tenant, present: None)
    monkeypatch.setenv(config.TENANT_ENV, _STUB_TENANT)
    return requests


@pytest.fixture
def offline_silver_step(monkeypatch: pytest.MonkeyPatch) -> None:
    """Everything `silver.run` touches besides the migration script."""
    monkeypatch.setattr(silver, "apply_create_databases", lambda: None)
    monkeypatch.setattr(silver, "ensure_task_config_tables", lambda: None)
    monkeypatch.setattr(silver, "_ch_client", _StubClient)
    monkeypatch.setattr(silver, "generate_rows", lambda client: None)


def _only(items: list[Any], what: str) -> Any:
    assert len(items) == 1, f"expected exactly one {what}, got {len(items)}"
    return items[0]


def _profiles_dir(argv: list[str]) -> str:
    return argv[argv.index("--profiles-dir") + 1]


def _run_script(
    script: Path, *args: str, env: dict[str, str] | None = None
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["bash", str(script), *args],
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )


def test_default_passes_no_flag(script_runs: list[ScriptRun]) -> None:
    """A plain gold build: bash <script>, nothing else."""
    silver.build_gold()

    argv, _ = _only(script_runs, "script run")
    assert argv[0] == "bash"
    assert "--full-refresh" not in argv


def test_full_refresh_appends_the_flag(script_runs: list[ScriptRun]) -> None:
    silver.build_gold(full_refresh=True)

    argv, _ = _only(script_runs, "script run")
    assert argv[-1] == "--full-refresh"


def test_flag_never_leaks_into_the_environment(script_runs: list[ScriptRun]) -> None:
    """DBT_FULL_REFRESH is reconcile-connectors' name; we must not set it.

    It is exported per sync there ("true" on a major bump), and env is
    inherited by every child — reusing it would couple the two subsystems.
    """
    silver.build_gold(full_refresh=True)

    _, env = _only(script_runs, "script run")
    assert "DBT_FULL_REFRESH" not in env


def test_the_selector_is_an_argument_not_an_environment_variable(
    script_runs: list[ScriptRun],
) -> None:
    """An inherited name would silently redirect somebody else's build."""
    silver.build_gold(dbt_select="tag:gold +identity_inputs")

    argv, env = _only(script_runs, "script run")
    assert argv[-2:] == ["--select", "tag:gold +identity_inputs"]
    assert not [name for name in env if name.startswith("DBT_GOLD")]


def test_the_migrations_run_builds_nothing(script_runs: list[ScriptRun]) -> None:
    """The Helm migrate Hook runs this script, and a deploy builds no models."""
    silver.apply_ch_migrations()

    argv, _ = _only(script_runs, "script run")
    assert argv == ["bash", str(_MIGRATIONS)]


@pytest.mark.usefixtures("offline_silver_step")
def test_silver_step_full_refreshes_the_identity_feeders(
    refresh_requests: list[dict[str, Any]],
) -> None:
    silver.run()

    request = refresh_requests[-1]
    assert request.get("full_refresh"), (
        "the silver step must full-refresh: it just replaced every silver "
        "relation the seed owns, so the incremental identity feeders have "
        "to be rebuilt from it rather than appended to"
    )
    assert silver.IDENTITY_INPUTS_SELECT in request["dbt_select"]


@pytest.mark.usefixtures("offline_silver_step")
def test_snapshots_are_pruned_between_their_sources_rebuild_and_the_main_build(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    order: list[str] = []
    monkeypatch.setattr(silver, "apply_ch_migrations", lambda: order.append("migrations"))
    monkeypatch.setattr(
        silver, "build_gold", lambda **kwargs: order.append(f"build {kwargs['dbt_select']}")
    )
    monkeypatch.setattr(
        silver,
        "prune_seeded_snapshots",
        lambda client, tenant, present: order.append(f"prune {tenant}"),
    )
    monkeypatch.setattr(
        silver, "existing_snapshots", lambda client: sorted(snapshots.SEEDED_SNAPSHOTS)
    )
    monkeypatch.setenv(config.TENANT_ENV, _STUB_TENANT)
    monkeypatch.setenv(config.CROSS_TENANT_FIXTURE_ENV, "1")

    silver.run()

    source_build = "build " + " ".join(f"+{model}" for model in snapshots.source_models())
    prunes = [f"prune {_STUB_TENANT}", f"prune {TENANT_OTHER}"]
    assert order[:4] == ["migrations", source_build, *prunes], order
    assert len(order) == 5 and silver.IDENTITY_INPUTS_SELECT in order[4], order


@pytest.mark.usefixtures("offline_silver_step")
def test_a_fresh_stand_rebuilds_and_prunes_no_snapshot(monkeypatch: pytest.MonkeyPatch) -> None:
    """Nothing to prune yet, and a source rebuild would build the identity map
    views before the main build has created the identity_inputs they read."""
    order: list[str] = []
    monkeypatch.setattr(silver, "apply_ch_migrations", lambda: order.append("migrations"))
    monkeypatch.setattr(
        silver, "build_gold", lambda **kwargs: order.append(f"build {kwargs['dbt_select']}")
    )
    monkeypatch.setattr(
        silver,
        "prune_seeded_snapshots",
        lambda client, tenant, present: order.append(f"prune {tenant}"),
    )
    monkeypatch.setattr(silver, "existing_snapshots", lambda client: [])
    monkeypatch.setenv(config.TENANT_ENV, _STUB_TENANT)

    silver.run()

    assert order[0] == "migrations", order
    assert len(order) == 2 and silver.IDENTITY_INPUTS_SELECT in order[1], (
        f"a fresh stand should go straight to the main build: {order}"
    )


def test_config_tables_exist_before_the_generators_write_them(
    monkeypatch: pytest.MonkeyPatch, refresh_requests: list[dict[str, Any]]
) -> None:
    """The generators INSERT into config.field_value_map; on a fresh stand dbt
    has never run, so run() must invoke the owning macro before generating —
    and the database that macro writes into stands before either of them."""
    order: list[str] = []
    monkeypatch.setattr(silver, "apply_create_databases", lambda: order.append("databases"))
    monkeypatch.setattr(silver, "ensure_task_config_tables", lambda: order.append("config_tables"))
    monkeypatch.setattr(silver, "_ch_client", _StubClient)
    monkeypatch.setattr(silver, "generate_rows", lambda client: order.append("generate"))

    silver.run()

    assert order == ["databases", "config_tables", "generate"]


def test_config_tables_come_from_the_owning_dbt_macro(script_runs: list[ScriptRun]) -> None:
    """No DDL copy and no profile copy: the seed runs the macro dbt's on-run-start
    owns, against a profile the one shared writer produced."""
    silver.ensure_task_config_tables()

    assert len(script_runs) == 2, f"expected a profile write then a dbt run, got {len(script_runs)}"
    (profile_argv, _), (dbt_argv, _) = script_runs

    assert Path(profile_argv[1]).name == "dbt_profiles.py"
    assert dbt_argv[:3] == ["dbt", "run-operation", "create_task_config_tables"]
    assert _profiles_dir(profile_argv) == _profiles_dir(dbt_argv), (
        "dbt must read the profile this run just wrote"
    )


def test_gold_step_does_not_full_refresh(refresh_requests: list[dict[str, Any]]) -> None:
    """`gold` rebuilds serving tables over an unchanged silver."""
    silver.run_gold()

    request = _only(refresh_requests, "migration request")
    assert not request.get("full_refresh", False)


def test_gold_step_builds_the_classes_gold_reads(refresh_requests: list[dict[str, Any]]) -> None:
    """A stand seeded before a class existed gets it from the gold step."""
    silver.run_gold()

    selected = _only(refresh_requests, "migration request")["dbt_select"].split()
    assert selected[0] == "tag:gold"
    assert "m365__collab_calendar_activity+" in selected


def test_unknown_argument_is_refused() -> None:
    for script in (_MIGRATIONS, _BUILD_GOLD):
        done = _run_script(script, "--nope")

        assert done.returncode == 2, f"should refuse: {script.name}"
        assert "unknown argument" in done.stderr


def test_help_prints_the_entire_header_block() -> None:
    """A fixed-line slice truncates silently as soon as the header grows."""
    for script in (_MIGRATIONS, _BUILD_GOLD):
        header = []
        for line in script.read_text().splitlines()[1:]:
            if not line.startswith("#"):
                break
            header.append(line.removeprefix("#").removeprefix(" "))

        done = _run_script(script, "--help")

        assert done.returncode == 0, f"should print help: {script.name}"
        assert done.stdout.splitlines() == header, (
            f"{script.name}: help output is not the whole header — the slice "
            "must end at the first non-comment line, not a hardcoded line number"
        )


def test_the_gold_build_documents_both_of_its_options() -> None:
    done = _run_script(_BUILD_GOLD, "--help")

    assert "--select" in done.stdout
    assert "--full-refresh" in done.stdout


def test_accepted_flag_falls_through_to_the_env_asserts() -> None:
    """Parsing --full-refresh must not short-circuit the script's contract.

    The stripped env is the point: the script must still reach its own
    CLICKHOUSE_* asserts rather than exit happy on a parsed flag.
    """
    done = _run_script(_BUILD_GOLD, "--full-refresh", env={"PATH": "/usr/bin:/bin"})

    assert done.returncode != 0
    assert "CLICKHOUSE_URL" in done.stderr


def test_the_script_forwards_its_flags_to_the_dbt_run() -> None:
    """Parsing --full-refresh is useless if the run never receives it."""
    body = _BUILD_GOLD.read_text()

    assert "_dbt_flags+=(--full-refresh)" in body
    run_lines = [ln for ln in body.splitlines() if "_dbt_flags[@]" in ln]
    assert run_lines, "the dbt invocation does not reference _dbt_flags"


def test_the_deploy_hook_runs_no_dbt() -> None:
    """A deploy builds no models (#3561) — a connector sync does."""
    body = _MIGRATIONS.read_text()
    offenders = [ln for ln in body.splitlines() if "dbt " in ln and not ln.lstrip().startswith("#")]

    assert not offenders, f"the deploy hook invokes dbt: {offenders}"
