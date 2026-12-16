"""The usage-events heal rebuilds a table that still names its tenant
`tenant_id`, and swaps the copy in only when it holds every row.

The heal runs against a stub of `_ch_http_query`: each statement it sends is
logged, and the answers are scripted. Nothing here needs a ClickHouse.
"""

from __future__ import annotations

import subprocess
from dataclasses import dataclass
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parents[1]

#: Each count answers from its own sequence, one value per call; the last value repeats.
STUB = r"""
set -euo pipefail
source "$SCRIPTS/lib/ch-exec.sh"
source "$SCRIPTS/lib/ch-topology.sh"
source "$SCRIPTS/lib/heal-usage-events-tenant-column.sh"
_next() {
  local file="$1" value
  value="$(head -n 1 "$file")"
  if [[ "$(wc -l < "$file")" -gt 1 ]]; then
    tail -n +2 "$file" > "$file.rest" && mv "$file.rest" "$file"
  fi
  echo "$value"
}
_ch_http_query() {
  local sql
  sql="$(cat)"
  printf '%s\n;;\n' "$sql" >> "$LOG"
  case "$sql" in
    *"name = 'tenant_id'"*) echo "$OLD" ;;
    *"now64(3)"*) echo 1767225600000 ;;
    *"AS month"*) printf '202611\n202612\n' ;;
    *"INSERT INTO product_usage.usage_events ("*) if [[ "$LATE_FAILS" == 1 ]]; then return 1; fi ;;
    *"SELECT count() FROM product_usage.usage_events__rebuild"*) _next "$COPIES" ;;
    *"SELECT count() FROM product_usage.usage_events"*) _next "$ROWS" ;;
    *) ;;
  esac
}
heal_usage_events_tenant_column
"""


@dataclass(frozen=True)
class Run:
    returncode: int
    statements: list[str]


def _heal(
    tmp_path: Path,
    *,
    old: str,
    rows: tuple[int, ...] = (10,),
    copies: tuple[int, ...] = (10,),
    late_fails: bool = False,
    cluster_mode: str = "false",
) -> Run:
    """`rows` answers the live table's counts in order, `copies` the `__rebuild` table's."""
    log = tmp_path / "statements.log"
    log.touch()
    rows_file = tmp_path / "rows"
    rows_file.write_text("".join(f"{n}\n" for n in rows))
    copies_file = tmp_path / "copies"
    copies_file.write_text("".join(f"{n}\n" for n in copies))
    result = subprocess.run(
        ["bash", "-c", STUB],
        env={
            "PATH": "/usr/bin:/bin",
            "SCRIPTS": str(SCRIPTS),
            "LOG": str(log),
            "OLD": old,
            "ROWS": str(rows_file),
            "COPIES": str(copies_file),
            "LATE_FAILS": "1" if late_fails else "0",
            "CLICKHOUSE_URL": "http://clickhouse.invalid:8123",
            "CLICKHOUSE_USER": "test",
            "CLICKHOUSE_PASSWORD": "test",
            "CLICKHOUSE_CLUSTER_MODE": cluster_mode,
            "CLICKHOUSE_CLUSTER_NAME": "example_cluster",
        },
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    statements = [s.strip() for s in log.read_text().split("\n;;\n") if s.strip()]
    return Run(result.returncode, statements)


def _sent(run: Run, verb: str) -> list[str]:
    return [s for s in run.statements if s.lstrip().upper().startswith(verb)]


def _drops_of_the_original(run: Run) -> list[str]:
    """A DROP of `__rebuild` after the first EXCHANGE drops the original table."""
    exchanged = False
    drops = []
    for statement in run.statements:
        if statement.startswith("EXCHANGE TABLES"):
            exchanged = True
        elif exchanged and statement.startswith("DROP TABLE"):
            drops.append(statement)
    return drops


def test_a_table_with_the_standard_column_is_left_alone(tmp_path: Path) -> None:
    run = _heal(tmp_path, old="0")

    assert run.returncode == 0, run.statements
    assert len(run.statements) == 1, run.statements


@pytest.mark.parametrize(("cluster_mode", "engine"), [("false", "MergeTree"), ("true", "ReplicatedMergeTree")])
def test_an_old_table_is_rebuilt_with_the_standard_column_and_swapped_in(
    tmp_path: Path, cluster_mode: str, engine: str
) -> None:
    run = _heal(tmp_path, old="1", cluster_mode=cluster_mode)

    creates = _sent(run, "CREATE TABLE")
    assert run.returncode == 0, run.statements
    assert len(creates) == 1 and "product_usage.usage_events__rebuild (" in creates[0], creates
    assert f"ENGINE = {engine}" in creates[0], creates[0]
    assert "ORDER BY (insight_tenant_id, ts, event_id)" in creates[0], creates[0]
    assert len(_sent(run, "EXCHANGE TABLES")) == 1, "the rebuilt table must be swapped in once"
    assert _drops_of_the_original(run), "the original must be dropped once the swap is verified"


def test_the_copy_runs_one_partition_per_request(tmp_path: Path) -> None:
    run = _heal(tmp_path, old="1")

    copies = [s for s in _sent(run, "INSERT INTO") if "usage_events__rebuild (" in s]
    assert [s.splitlines()[-1] for s in copies] == ["WHERE toYYYYMM(ts) = 202611", "WHERE toYYYYMM(ts) = 202612"]
    for copy in copies:
        assert "(event_id, ts, insight_tenant_id," in copy and "SELECT event_id, ts, tenant_id," in copy, copy


def test_late_rows_are_carried_over_from_a_bounded_window(tmp_path: Path) -> None:
    run = _heal(tmp_path, old="1", rows=(10, 12, 12), copies=(10, 12))

    late = [s for s in _sent(run, "INSERT INTO") if s.startswith("INSERT INTO product_usage.usage_events (")]
    assert run.returncode == 0, run.statements
    assert len(late) == 1, run.statements
    assert late[0].count("ts >= fromUnixTimestamp64Milli(1767225600000) - INTERVAL 25 HOUR") == 2, late[0]


def test_a_short_copy_keeps_the_original_table(tmp_path: Path) -> None:
    run = _heal(tmp_path, old="1", rows=(10,), copies=(9,))

    assert run.returncode != 0, "the heal must stop on a copy that lost rows"
    assert not _sent(run, "EXCHANGE TABLES"), run.statements


@pytest.mark.parametrize(
    ("rows", "copies", "late_fails"),
    [((10, 12, 12), (10, 12), True), ((10, 10, 9), (10, 10), False)],
    ids=["the late-row insert fails", "the swapped-in table is short"],
)
def test_a_failure_after_the_swap_puts_the_original_back(
    tmp_path: Path, rows: tuple[int, ...], copies: tuple[int, ...], late_fails: bool
) -> None:
    run = _heal(tmp_path, old="1", rows=rows, copies=copies, late_fails=late_fails)

    assert run.returncode != 0, run.statements
    assert len(_sent(run, "EXCHANGE TABLES")) == 2, "the original must be swapped back"
    assert not _drops_of_the_original(run), "the original must survive a failed swap"


@pytest.mark.parametrize("old", ["", "not a number"], ids=["probe empty", "probe unreadable"])
def test_an_unreadable_column_probe_changes_nothing(tmp_path: Path, old: str) -> None:
    run = _heal(tmp_path, old=old)

    assert run.returncode != 0, "an unreadable probe must stop the deploy"
    for verb in ("CREATE TABLE", "INSERT INTO", "EXCHANGE TABLES", "DROP TABLE"):
        assert not _sent(run, verb), f"{old!r}: sent {verb} after a failed probe"
