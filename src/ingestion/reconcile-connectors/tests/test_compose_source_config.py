from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parents[1]
SPEC = json.dumps(
    {
        "connectionSpecification": {
            "properties": {
                "page_size": {"type": "integer"},
                "ratio": {"type": "number"},
                "dry_run": {"type": "boolean"},
                "lookback": {"type": ["null", "integer"]},
                "label": {"type": ["string", "integer"]},
                "org": {"type": "string"},
                "names": {"type": "array", "items": {"type": "string"}},
                "limits": {"type": "object"},
                "optional_names": {"type": ["null", "array"]},
                "untyped": {"title": "Example"},
            }
        }
    }
)


def compose(tmp_path: Path, data: dict[str, Any], spec: str) -> subprocess.CompletedProcess[str]:
    (tmp_path / "spec.json").write_text(spec)
    return subprocess.run(
        [
            sys.executable,
            str(ROOT / "python" / "compose_source_config.py"),
            *("--tenant-id", "example-tenant", "--source-id", "main", "--spec-file", str(tmp_path / "spec.json")),
        ],
        input=json.dumps(data),
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.parametrize(
    ("key", "value", "typed"),
    [
        ("page_size", "50", 50),
        ("page_size", "-3", -3),
        ("page_size", 50, 50),
        ("ratio", "1.5", 1.5),
        ("ratio", "2", 2),
        ("ratio", "0.5", 0.5),
        ("ratio", "-0", 0),
        ("ratio", "1e3", 1000.0),
        ("dry_run", "true", True),
        ("dry_run", "false", False),
        ("lookback", "7", 7),
        ("label", "50", "50"),
        ("org", "50", "50"),
        ("undeclared", "50", "50"),
        ("names", '["example"]', ["example"]),
        ("names", "example", "example"),
        ("names", "[" * 100_000, "[" * 100_000),
        ("optional_names", "[7]", [7]),
        ("limits", '{"example": 1}', {"example": 1}),
        ("untyped", "[7]", [7]),
        ("undeclared", '["example"]', ["example"]),
        ("org", "[0]", "[0]"),
        ("org", '{"example": 1}', '{"example": 1}'),
        ("label", "[0]", "[0]"),
    ],
)
def test_a_value_gets_the_type_that_the_spec_declares(tmp_path: Path, key: str, value: Any, typed: Any) -> None:
    done = compose(tmp_path, {key: value}, SPEC)

    assert done.returncode == 0, done.stderr
    composed = json.loads(done.stdout)[key]
    assert (composed, type(composed)) == (typed, type(typed)), f"should give {typed!r} for {value!r}"


@pytest.mark.parametrize(
    ("key", "value", "reason"),
    [
        ("page_size", "fifty", "The field page_size needs a whole number."),
        ("page_size", "1.5", "The field page_size needs a whole number."),
        ("page_size", "9" * 5000, "The field page_size needs a whole number."),
        ("ratio", "NaN", "The field ratio needs a number."),
        ("ratio", "1,5", "The field ratio needs a number."),
        ("ratio", "007", "The field ratio needs a number."),
        ("ratio", "01.5", "The field ratio needs a number."),
        ("ratio", "1e999", "The field ratio needs a number."),
        ("ratio", "-1e999", "The field ratio needs a number."),
        ("ratio", "1" + "0" * 5000, "The field ratio needs a number."),
        ("dry_run", "yes", "The field dry_run needs true or false."),
        ("page_size", "[1]", "The field page_size needs a whole number."),
        ("dry_run", "True", "The field dry_run needs true or false."),
    ],
)
def test_a_value_without_the_type_of_the_spec_is_refused_with_its_key_only(
    tmp_path: Path, key: str, value: str, reason: str
) -> None:
    done = compose(tmp_path, {key: value}, SPEC)

    assert (done.returncode, done.stdout.strip()) == (3, reason), f"should refuse {value[:20]!r}"


@pytest.mark.parametrize("spec", [SPEC, ""], ids=["spec", "no readable spec"])
@pytest.mark.parametrize("key", ["page_size", "ratio", "dry_run", "lookback", "label", "org", "names", "undeclared"])
def test_an_empty_saved_value_is_absent(tmp_path: Path, key: str, spec: str) -> None:
    done = compose(tmp_path, {key: "", "kept": "example"}, spec)

    assert done.returncode == 0, done.stderr
    composed = json.loads(done.stdout)
    assert (key in composed, composed["kept"]) == (False, "example"), f"should leave out {key}"


@pytest.mark.parametrize("spec", ["", "{}", json.dumps({"connectionSpecification": {"properties": []}})])
def test_a_spec_without_readable_properties_gives_only_lists_and_objects_a_type(tmp_path: Path, spec: str) -> None:
    done = compose(tmp_path, {"page_size": "50", "names": '["example"]'}, spec)

    assert done.returncode == 0, done.stderr
    composed = json.loads(done.stdout)
    assert (composed["page_size"], composed["names"]) == ("50", ["example"])
