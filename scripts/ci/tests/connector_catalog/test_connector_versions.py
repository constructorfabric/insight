from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import connector_versions

CONNECTOR = Path("src/ingestion/connectors/example-area/example")
MANIFEST = "spec:\n  page_size: 1\n"


def _commit(root: Path, manifest: str, version: str) -> None:
    directory = root / CONNECTOR
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "connector.yaml").write_text(manifest, encoding="utf-8")
    (directory / "descriptor.yaml").write_text(f'name: example\nversion: "{version}"\n', encoding="utf-8")
    identity = ("-c", "user.name=Example", "-c", "user.email=user@example.com", "-c", "commit.gpgsign=false")
    for command in (("add", "."), (*identity, "commit", "-q", "--allow-empty", "-m", "example")):
        subprocess.run(["git", *command], cwd=root, check=True)


@pytest.mark.parametrize(
    ("manifest", "version", "refused"),
    [
        pytest.param("spec:\n  page_size: 2\n", "1.0.0", True, id="changed value, same version"),
        pytest.param("spec:\n  page_size: true\n", "1.0.0", True, id="changed type, same version"),
        pytest.param("spec:\n  page_size: 2\n", "1.1.0", False, id="changed value, new version"),
        pytest.param("# note\nspec: {page_size: 1}\n", "1.0.0", False, id="only comments and layout"),
        pytest.param(MANIFEST, "1.0.0", False, id="no change"),
        pytest.param(MANIFEST, "1.1.0", False, id="only the version"),
    ],
)
def test_a_changed_manifest_needs_a_new_version(tmp_path: Path, manifest: str, version: str, refused: bool) -> None:
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=tmp_path, check=True)
    _commit(tmp_path, MANIFEST, "1.0.0")
    subprocess.run(["git", "switch", "-q", "-c", "change"], cwd=tmp_path, check=True)
    _commit(tmp_path, manifest, version)

    found = connector_versions.problems(tmp_path, "main")

    assert [problem.split(":")[0] for problem in found] == (["example"] if refused else [])


def test_a_new_connector_needs_no_second_version(tmp_path: Path) -> None:
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=tmp_path, check=True)
    identity = ("-c", "user.name=Example", "-c", "user.email=user@example.com", "-c", "commit.gpgsign=false")
    subprocess.run(["git", *identity, "commit", "-q", "--allow-empty", "-m", "base"], cwd=tmp_path, check=True)
    subprocess.run(["git", "switch", "-q", "-c", "change"], cwd=tmp_path, check=True)
    _commit(tmp_path, MANIFEST, "1.0.0")

    assert connector_versions.problems(tmp_path, "main") == []
