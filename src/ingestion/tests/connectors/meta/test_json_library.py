from __future__ import annotations

import importlib.metadata
from pathlib import Path

import meteorjson
import orjson

_REPO = Path(__file__).resolve().parents[5]


def _locks() -> tuple[Path, ...]:
    locks: list[Path] = []
    for lock in sorted(_REPO.rglob("uv.lock")):
        if ".venv" in lock.parts:
            continue
        locks.append(lock)
    return tuple(locks)


def test_no_lock_pins_the_orjson_distribution() -> None:
    for lock in _locks():
        text = f"\n{lock.read_text()}"
        assert '\nname = "orjson"\n' not in text, f"{lock} still pins orjson"


def test_airbyte_cdk_locks_pin_meteorjson() -> None:
    for lock in _locks():
        text = f"\n{lock.read_text()}"
        if '\nname = "airbyte-cdk"\n' not in text:
            continue
        assert '\nname = "meteorjson"\n' in text, f"{lock} does not pin meteorjson"


def test_orjson_distribution_is_absent() -> None:
    try:
        version = importlib.metadata.version("orjson")
    except importlib.metadata.PackageNotFoundError:
        return
    raise AssertionError(f"orjson {version} is installed")


def test_import_orjson_resolves_to_meteorjson() -> None:
    assert Path(orjson.__file__).resolve() == Path(meteorjson.__file__).resolve()
    assert orjson.dumps({"k": 1}) == meteorjson.dumps({"k": 1})
