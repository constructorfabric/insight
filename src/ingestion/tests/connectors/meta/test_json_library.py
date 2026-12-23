from __future__ import annotations

import importlib.metadata
from pathlib import Path

import meteorjson
import orjson


def test_orjson_distribution_is_absent() -> None:
    try:
        version = importlib.metadata.version("orjson")
    except importlib.metadata.PackageNotFoundError:
        return
    raise AssertionError(f"orjson {version} is installed")


def test_import_orjson_resolves_to_meteorjson() -> None:
    assert Path(orjson.__file__).resolve() == Path(meteorjson.__file__).resolve()
    assert orjson.dumps({"k": 1}) == meteorjson.dumps({"k": 1})
