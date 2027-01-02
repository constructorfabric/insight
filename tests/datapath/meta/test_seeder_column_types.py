"""A fixture schema matches a live column whose type differs only in storage or display."""

from __future__ import annotations

import pytest
from insight_datapath.ch_seeder import _types_compatible


@pytest.mark.parametrize(
    ("declared", "live", "compatible"),
    [
        ("Nullable(DateTime64(3))", "Nullable(DateTime64(3, 'UTC'))", True),
        ("Nullable(DateTime64(3))", "DateTime64(3)", True),
        ("Nullable(String)", "LowCardinality(String)", True),
        ("Nullable(DateTime64(3))", "DateTime64(6, 'UTC')", False),
        ("Nullable(DateTime64(3))", "String", False),
    ],
)
def test_a_timezone_does_not_change_a_columns_type(
    declared: str, live: str, compatible: bool
) -> None:
    assert _types_compatible(declared, live) is compatible, f"{declared} against {live}"
