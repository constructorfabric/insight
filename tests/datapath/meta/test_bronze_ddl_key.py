"""The bronze DDL cache key changes with every input that shapes bronze."""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest
from insight_datapath import bronze_cache
from insight_datapath.bronze_cache import KEY_PATHS, BronzeKeyError, cache_dir, cache_key

COMPOSE = """\
services:
  clickhouse:
    image: clickhouse/clickhouse-server:25.7.5
"""

#: One file per entry of KEY_PATHS, so each input is shown to move the key.
INPUTS = {
    "src/ingestion/connectors/git/example/descriptor.yaml": "name: example\n",
    "src/ingestion/scripts/bootstrap-db/pins.env": "DESTINATION_CLICKHOUSE_IMAGE=airbyte/destination-clickhouse:1\n",
    "src/ingestion/reconcile-connectors/python/compose_destination_config.py": "print('{}')\n",
    "tests/lib/insight_datapath/bronze.py": '"""creates bronze"""\n',
    "tests/lib/insight_datapath/bronze_cache.py": '"""keys bronze"""\n',
}


def _git(repo: Path, *args: str) -> None:
    subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True)


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    if shutil.which("git") is None:
        pytest.skip("git is not on PATH")
    _git(tmp_path, "init", "-q")
    (tmp_path / "docker-compose.yml").write_text(COMPOSE, encoding="utf-8")
    (tmp_path / ".gitignore").write_text("__pycache__/\n", encoding="utf-8")
    for rel, body in INPUTS.items():
        path = tmp_path / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(body, encoding="utf-8")
    _git(tmp_path, "add", "-A")
    return tmp_path


def test_every_key_path_has_an_input_in_the_fixture() -> None:
    covered = {
        path
        for path in KEY_PATHS
        if any(rel == path or rel.startswith(f"{path}/") for rel in INPUTS)
    }
    assert covered == set(KEY_PATHS), f"no fixture input under {set(KEY_PATHS) - covered}"


def test_the_key_is_stable_for_the_same_inputs(repo: Path) -> None:
    assert cache_key(repo, environ={}) == cache_key(repo, environ={})


@pytest.mark.parametrize("rel", sorted(INPUTS))
def test_a_changed_input_file_changes_the_key(repo: Path, rel: str) -> None:
    before = cache_key(repo, environ={})
    with (repo / rel).open("a", encoding="utf-8") as handle:
        handle.write("# changed\n")
    assert cache_key(repo, environ={}) != before, f"should change the key: {rel}"


def test_a_new_untracked_connector_file_changes_the_key(repo: Path) -> None:
    before = cache_key(repo, environ={})
    added = repo / "src/ingestion/connectors/git/example/connector.yaml"
    added.write_text("streams: []\n", encoding="utf-8")
    assert cache_key(repo, environ={}) != before


def test_a_removed_input_file_changes_the_key(repo: Path) -> None:
    before = cache_key(repo, environ={})
    (repo / "src/ingestion/connectors/git/example/descriptor.yaml").unlink()
    assert cache_key(repo, environ={}) != before


def test_a_renamed_input_file_changes_the_key(repo: Path) -> None:
    before = cache_key(repo, environ={})
    old = repo / "src/ingestion/connectors/git/example/descriptor.yaml"
    old.rename(old.with_name("descriptor.yml"))
    assert cache_key(repo, environ={}) != before


def test_an_ignored_file_leaves_the_key_alone(repo: Path) -> None:
    before = cache_key(repo, environ={})
    junk = repo / "src/ingestion/connectors/git/example/__pycache__/x.pyc"
    junk.parent.mkdir(parents=True)
    junk.write_bytes(b"\0")
    assert cache_key(repo, environ={}) == before


def test_a_file_outside_the_inputs_leaves_the_key_alone(repo: Path) -> None:
    before = cache_key(repo, environ={})
    (repo / "README.md").write_text("unrelated\n", encoding="utf-8")
    assert cache_key(repo, environ={}) == before


def test_a_changed_clickhouse_image_changes_the_key(repo: Path) -> None:
    before = cache_key(repo, environ={})
    compose = repo / "docker-compose.yml"
    compose.write_text(COMPOSE.replace("25.7.5", "25.8.1"), encoding="utf-8")
    assert cache_key(repo, environ={}) != before


@pytest.mark.parametrize("name", bronze_cache.KEY_ENV)
def test_a_changed_topology_changes_the_key(repo: Path, name: str) -> None:
    assert cache_key(repo, environ={name: "true"}) != cache_key(repo, environ={})


def test_a_compose_file_without_one_clickhouse_image_gives_no_key(repo: Path) -> None:
    (repo / "docker-compose.yml").write_text("services: {}\n", encoding="utf-8")
    with pytest.raises(BronzeKeyError, match="clickhouse-server"):
        cache_key(repo, environ={})


def test_this_tree_has_a_key() -> None:
    repo_root = Path(__file__).resolve().parents[3]
    assert len(cache_key(repo_root)) == 32


@pytest.mark.parametrize(
    ("environ", "expected"),
    [
        ({"INSIGHT_BRONZE_DDL_CACHE": "off"}, None),
        ({"INSIGHT_BRONZE_DDL_CACHE": "/ci/bronze-ddl"}, Path("/ci/bronze-ddl")),
        ({"XDG_CACHE_HOME": "/xdg"}, Path("/xdg/insight/bronze-ddl")),
    ],
)
def test_the_cache_directory_follows_the_environment(
    environ: dict[str, str], expected: Path | None
) -> None:
    assert cache_dir(environ) == expected, f"for {environ}"


def test_the_cache_keeps_only_the_most_recently_used_dumps(tmp_path: Path) -> None:
    for age, key in enumerate(["a", "b", "c", "d"]):
        bronze_cache.write_dump(bronze_cache.dump_path(tmp_path, key), "{}", keep=3)
        stamp = 1_000_000 + age
        os.utime(bronze_cache.dump_path(tmp_path, key), (stamp, stamp))
    assert bronze_cache.read_dump(bronze_cache.dump_path(tmp_path, "b")) == "{}"

    bronze_cache.write_dump(bronze_cache.dump_path(tmp_path, "e"), "{}", keep=3)

    assert sorted(p.stem for p in tmp_path.glob("*.json")) == ["b", "d", "e"]
