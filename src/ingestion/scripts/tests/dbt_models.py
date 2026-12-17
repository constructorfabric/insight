"""The dbt model files that the static warehouse guards scan."""

from __future__ import annotations

from pathlib import Path

INGESTION = Path(__file__).resolve().parents[2]
MODEL_ROOTS = (INGESTION / "connectors", INGESTION / "dbt", INGESTION / "silver", INGESTION / "gold")


def models() -> list[Path]:
    return sorted(
        path
        for root in MODEL_ROOTS
        for path in root.rglob("*.sql")
        if ".venv" not in path.parts and "target" not in path.parts
    )
