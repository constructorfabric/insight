"""`ch_string_literal` turns any password into one closed SQL string literal."""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest

CH_EXEC = Path(__file__).resolve().parents[1] / "lib" / "ch-exec.sh"


def literal(value: str) -> str:
    result = subprocess.run(
        ["bash", "-c", 'source "$CH_EXEC" && ch_string_literal "$VALUE"'],
        env={
            "CH_EXEC": str(CH_EXEC),
            "VALUE": value,
            "CLICKHOUSE_URL": "http://127.0.0.1:1",
            "CLICKHOUSE_USER": "u",
            "CLICKHOUSE_PASSWORD": "p",
            "PATH": "/usr/bin:/bin",
        },
        capture_output=True,
        text=True,
        check=True,
    )
    return result.stdout


@pytest.mark.parametrize(
    ("value", "expected"),
    [
        ("plain", "'plain'"),
        ("", "''"),
        ("it's", "'it\\'s'"),
        ("back\\slash", "'back\\\\slash'"),
        ("trailing\\", "'trailing\\\\'"),
        ("\\'", "'\\\\\\''"),
        ("a';\\b", "'a\\';\\\\b'"),
        ("x'; DROP USER admin; --", "'x\\'; DROP USER admin; --'"),
        ("amp&ersand", "'amp&ersand'"),
    ],
)
def test_every_quote_and_backslash_stays_inside_the_literal(value: str, expected: str) -> None:
    assert literal(value) == expected, f"should escape: {value!r}"
