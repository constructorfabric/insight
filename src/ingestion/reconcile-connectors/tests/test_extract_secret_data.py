from __future__ import annotations

import base64
import json
import subprocess
import sys
from pathlib import Path

import pytest

EXTRACT = Path(__file__).resolve().parents[1] / "python" / "extract_secret_data.py"
DIGITS = "7" * 4301
NESTED = "[" * 100_000


@pytest.mark.parametrize(
    ("value", "extracted"),
    [
        ("example-token", "example-token"),
        ("42", "42"),
        ('{"a": 1}', '{"a": 1}'),
        ("[7, 12]", "[7, 12]"),
        (DIGITS, DIGITS),
        (NESTED, NESTED),
    ],
    ids=["text", "number", "object", "list", "number-past-the-digit-limit", "nested-past-the-recursion-limit"],
)
def test_each_data_value_is_kept_as_text(value: str, extracted: str) -> None:
    secret = {"data": {"field": base64.b64encode(value.encode()).decode()}}

    result = subprocess.run(
        [sys.executable, str(EXTRACT)], input=json.dumps(secret), capture_output=True, text=True, check=False
    )

    assert result.returncode == 0, result.stderr
    assert json.loads(result.stdout) == {"field": extracted}
