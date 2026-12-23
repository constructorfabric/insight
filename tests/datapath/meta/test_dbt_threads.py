from __future__ import annotations

from pathlib import Path

import pytest
import yaml
from insight_datapath.dbt_runner import (
    DEFAULT_THREADS,
    THREADS_ENV,
    DbtError,
    DbtRunner,
    dbt_threads,
)
from insight_datapath.instance import InstanceConfig

INSTANCE = InstanceConfig(
    ch_host="127.0.0.1",
    ch_http_port=8123,
    ch_user="user",
    ch_password="password",
    ch_database="insight",
    mariadb_host="127.0.0.1",
    mariadb_port=3306,
    mariadb_user="user",
    mariadb_password="password",
    mariadb_database="analytics",
    source="test",
)


@pytest.mark.parametrize(
    ("raw", "expected"),
    [(None, DEFAULT_THREADS), ("", DEFAULT_THREADS), ("  ", DEFAULT_THREADS), ("2", 2), (" 8 ", 8)],
)
def test_the_thread_count_comes_from_the_environment_or_the_default(
    raw: str | None, expected: int
) -> None:
    environ = {} if raw is None else {THREADS_ENV: raw}
    assert dbt_threads(environ) == expected, f"should read {raw!r} as {expected}"


@pytest.mark.parametrize("raw", ["0", "-2", "four", "2.5"])
def test_a_thread_count_dbt_cannot_run_is_refused(raw: str) -> None:
    with pytest.raises(DbtError, match=THREADS_ENV):
        dbt_threads({THREADS_ENV: raw})


def test_the_written_profile_runs_the_thread_count_the_environment_asks_for(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv(THREADS_ENV, "3")
    runner = DbtRunner(INSTANCE, project_dir=tmp_path, target_dir=tmp_path / "target")

    runner._write_profiles()

    profiles = yaml.safe_load((runner.profiles_dir / "profiles.yml").read_text(encoding="utf-8"))
    outputs = profiles["ingestion"]["outputs"]
    assert [output["threads"] for output in outputs.values()] == [3], f"profile outputs: {outputs}"
