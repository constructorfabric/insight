"""A warehouse below the floor stops the deploy before any migration or heal.

The deploy hook keeps no ledger: a heal every supported upgrade path has
already run is retired, and the shape it converged becomes a floor fact in
`lib/warehouse-floor.sh`. A warehouse still holding the older shape skipped
those releases, and nothing in this hook would converge it any more — so the
hook refuses it by name, before it touches anything, instead of leaving the
next dbt run to fail on it.

The guard runs against a stub of `_ch_http_query`: the statement it sends is
logged, and the answer is scripted.
"""

from __future__ import annotations

import os
import subprocess
import uuid
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parents[1]
HOOK = SCRIPTS / "apply-ch-migrations.sh"

GUARD = "ch_assert_floor"
COPIES_GUARD = "ch_assert_no_tenant_copies"
LIVE_CH_URL = os.environ.get("INGESTION_SCRIPTS_TEST_CH_URL")
REACHED_THE_END = "HOOK CONTINUED"
FAIL = "<fail>"

STUB = rf"""
set -euo pipefail
export CLICKHOUSE_URL=http://127.0.0.1:1 CLICKHOUSE_USER=u CLICKHOUSE_PASSWORD=p
source "$SCRIPTS/lib/ch-exec.sh"
source "$SCRIPTS/lib/warehouse-floor.sh"
_ch_http_query() {{
  cat >> "$LOG"
  [[ "$ANSWER" == "{FAIL}" ]] && return 22
  printf '%b' "$ANSWER"
}}
"$GUARD"
echo '{REACHED_THE_END}'
"""


def run(answer: str, tmp_path: Path, guard: str = GUARD) -> tuple[subprocess.CompletedProcess[str], str]:
    log = tmp_path / "statements.log"
    log.touch()
    result = subprocess.run(
        ["bash", "-c", STUB],
        capture_output=True,
        text=True,
        env={"PATH": "/usr/bin:/bin", "SCRIPTS": str(SCRIPTS), "LOG": str(log), "ANSWER": answer, "GUARD": guard},
        check=False,
    )
    return result, log.read_text()


def test_a_warehouse_at_the_floor_passes(tmp_path: Path) -> None:
    result, _ = run("", tmp_path)

    assert result.returncode == 0, result.stderr
    assert REACHED_THE_END in result.stdout


def test_a_warehouse_below_the_floor_is_refused_by_name(tmp_path: Path) -> None:
    below = "staging.cursor__ai_dev_usage.tool_label: left the contract, still stands\\n"
    result, _ = run(below, tmp_path)

    assert result.returncode != 0, result
    assert REACHED_THE_END not in result.stdout, "the hook carried on over a warehouse below the floor"
    assert "staging.cursor__ai_dev_usage.tool_label" in result.stderr, result.stderr
    assert "0.7.232" in result.stderr, "the refusal must name the release to go through"


def test_a_probe_that_did_not_answer_is_not_read_as_at_the_floor(tmp_path: Path) -> None:
    result, _ = run(FAIL, tmp_path)

    assert result.returncode != 0, result
    assert REACHED_THE_END not in result.stdout, "an unanswered probe was read as a warehouse at the floor"
    assert "could not read" in result.stderr, result.stderr


@pytest.mark.parametrize(
    "fact",
    [
        "('staging', 'cursor__ai_dev_usage', 'tool_label', 'absent')",
        "('staging', 'github__commits', 'patch_id', 'present')",
        "('staging', 'jira__availability_events', 'event_kind', 'string')",
        "('staging', 'gitlab__pull_requests', 'lines_added', 'nullable')",
        "('bronze_jira', 'jira_comments', 'jira_id', 'present')",
        "('bronze_jira', 'jira_issue', 'jira_id', 'string')",
        "('staging', 'bitbucket_cloud__commits', 'committer_date', 'present')",
        "('staging', 'jira__issue_link_snapshot', 'insight_tenant_id', 'present')",
    ],
)
def test_the_probe_states_each_kind_of_fact(fact: str, tmp_path: Path) -> None:
    _, sent = run("", tmp_path)

    assert fact in sent, f"the floor probe should carry {fact}"


def test_the_copies_probe_reads_every_database_of_the_migration(tmp_path: Path) -> None:
    _, sent = run("", tmp_path, COPIES_GUARD)

    assert r"t.database LIKE 'bronze\_%' OR t.database IN ('config', 'staging', 'silver', 'insight')" in sent


def test_the_probe_refuses_legacy_column_names(tmp_path: Path) -> None:
    _, sent = run("", tmp_path)

    assert "name IN ('tenant_id', 'source_id')" in sent


def test_a_retained_tenant_copy_stops_the_deploy_and_asks_for_a_manual_drop(tmp_path: Path) -> None:
    result, _ = run("bronze_zoom.users__tenant_backup\\n", tmp_path, COPIES_GUARD)

    assert result.returncode != 0, result
    assert REACHED_THE_END not in result.stdout
    assert "bronze_zoom.users__tenant_backup" in result.stderr
    assert "drop the copy by hand" in result.stderr, result.stderr
    assert "0.7.232" not in result.stderr, "no release removes the copies"


def test_a_warehouse_without_tenant_copies_passes(tmp_path: Path) -> None:
    result, _ = run("", tmp_path, COPIES_GUARD)

    assert result.returncode == 0, result.stderr
    assert REACHED_THE_END in result.stdout


def test_an_unanswered_copies_probe_stops_the_deploy(tmp_path: Path) -> None:
    result, _ = run(FAIL, tmp_path, COPIES_GUARD)

    assert result.returncode != 0, result
    assert "could not read" in result.stderr, result.stderr


@pytest.mark.skipif(not LIVE_CH_URL, reason="INGESTION_SCRIPTS_TEST_CH_URL is not set")
def test_the_copies_probe_lists_copies_and_no_live_stream() -> None:
    database = f"bronze_copies_{uuid.uuid4().hex[:8]}"
    live = ["users", "users__tenant_backup_events", "users__tenant_copy_2", "users__tenant_backups"]
    copies = ["users__tenant_copy", "users__tenant_backup", "users__tenant_backup_12", "gone__tenant_backup"]
    creates = "".join(
        f"CREATE TABLE {database}.{table} (insight_tenant_id Nullable(String)) ENGINE = MergeTree ORDER BY tuple();\n"
        for table in live + copies
    )
    script = f"""
set -euo pipefail
source "{SCRIPTS}/lib/ch-exec.sh"
source "{SCRIPTS}/lib/warehouse-floor.sh"
trap 'run_ch <<< "DROP DATABASE {database}; DROP DATABASE archive_{database};"' EXIT
run_ch <<'SQL'
CREATE DATABASE {database};
CREATE DATABASE archive_{database};
{creates}CREATE TABLE archive_{database}.users__tenant_backup (id String) ENGINE = MergeTree ORDER BY tuple();
SQL
{COPIES_GUARD}
"""
    result = subprocess.run(
        ["bash", "-c", script],
        capture_output=True,
        text=True,
        env={
            **os.environ,
            "CLICKHOUSE_URL": str(LIVE_CH_URL),
            "CLICKHOUSE_USER": os.environ.get("INGESTION_SCRIPTS_TEST_CH_USER", "default"),
            "CLICKHOUSE_PASSWORD": os.environ.get("INGESTION_SCRIPTS_TEST_CH_PASSWORD", ""),
        },
        check=False,
    )

    assert result.returncode != 0, result
    listed = [line.strip() for line in result.stderr.splitlines() if "_copies_" in line]
    assert sorted(listed) == sorted(
        [f"{database}.{table}" for table in copies[:3]] + [f"{database}.gone__tenant_backup: its live table is missing"]
    ), result.stderr


def test_the_guard_runs_before_any_migration_or_heal() -> None:
    """A heal or migration applied first would change the very shapes the guard
    reads, and a refused deploy must leave the warehouse as it found it."""
    lines = [line for line in HOOK.read_text().splitlines() if not line.strip().startswith("#")]
    text = "\n".join(lines)
    called = [line.strip() for line in lines if line.strip().startswith(GUARD)]

    assert called, f"{HOOK.name} never checks the floor"
    assert all("||" not in call and "if " not in call for call in called), f"the guard must stop the hook: {called}"
    assert text.index("create-databases.sh") < text.index(GUARD), (
        "the floor reports a tenant copy with the wrong remedy"
    )
    assert text.index(GUARD) < text.index('migrations"/*.sql'), "a migration runs before the floor is checked"
    assert text.index(GUARD) < text.index("run_ch"), "a heal runs before the floor is checked"


def test_the_copies_guard_runs_before_anything_else_in_the_pre_upgrade_script() -> None:
    lines = [line.strip() for line in (SCRIPTS / "create-databases.sh").read_text().splitlines()]

    assert COPIES_GUARD in lines
    guard = lines.index(COPIES_GUARD)
    assert guard < next(i for i, line in enumerate(lines) if line.startswith("ch_assert_topology"))
    assert not [line for line in lines[:guard] if line.startswith("bash ") or "run_ch" in line]
