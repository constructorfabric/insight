"""The table of connector removals. Every silver union reads it, so a rig creates it before its first dbt run."""

from __future__ import annotations

from collections.abc import Callable
from pathlib import Path

MIGRATION = Path(__file__).resolve().parents[2] / "scripts" / "migrations" / "20261222000000_connector-removals.sql"


def create_removals(execute: Callable[[str], object]) -> None:
    execute("CREATE DATABASE IF NOT EXISTS ingestion_history")
    for statement in MIGRATION.read_text(encoding="utf-8").split(";\n"):
        if statement.strip():
            execute(statement)
