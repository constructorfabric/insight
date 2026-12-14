from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]


@pytest.mark.parametrize(
    ("deploy", "overrides", "expected_database"),
    [
        ("true", [], "insight_v3"),
        ("false", [], "insight_v3"),
        pytest.param("true", ["--set", "insightV3Core.databaseName=example_v3"], "example_v3", id="custom-database"),
    ],
)
def test_platform_config_names_the_v3_database_whether_or_not_v3_core_is_deployed(
    deploy: str, overrides: list[str], expected_database: str
) -> None:
    result = subprocess.run(
        [
            "helm",
            "template",
            "contract",
            str(CHART),
            "-f",
            str(CHART / "tests/values.yaml"),
            "--set",
            f"global.insightV3Core.deploy={deploy}",
            *overrides,
            "--show-only",
            "templates/platform-config.yaml",
        ],
        check=True,
        capture_output=True,
        text=True,
        timeout=60,
    )
    data = yaml.safe_load(result.stdout)["data"]

    assert data["MARIADB_V3_DATABASE"] == expected_database


@pytest.mark.parametrize("enabled", ["true", "false"])
def test_platform_config_declares_whether_the_sql_api_is_enabled(enabled: str) -> None:
    result = subprocess.run(
        [
            "helm",
            "template",
            "contract",
            str(CHART),
            "-f",
            str(CHART / "tests/values.yaml"),
            "--set",
            f"global.sqlApi.enabled={enabled}",
            "--show-only",
            "templates/platform-config.yaml",
        ],
        check=True,
        capture_output=True,
        text=True,
        timeout=60,
    )
    data = yaml.safe_load(result.stdout)["data"]

    assert data["SQL_API_ENABLED"] == enabled
