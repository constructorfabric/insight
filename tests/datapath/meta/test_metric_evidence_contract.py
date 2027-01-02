import ast
import re
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[3]
DEFINITIONS = ROOT / "src/backend/services/analytics/src/domain/metric_definitions"
DBT = ROOT / "src/ingestion/dbt"


def _dbt_source(path: str) -> str:
    sql = (DBT / path).read_text(encoding="utf-8")
    return re.sub(r"\{#.*?#\}|/\*.*?\*/|--[^\n]*", "", sql, flags=re.S)


def test_evidence_column_types_match_the_analytics_validator() -> None:
    validator = (DEFINITIONS / "validator.rs").read_text(encoding="utf-8")
    validator = re.sub(r"//[^\n]*|/\*.*?\*/", "", validator, flags=re.S)
    constant = re.search(r"const EVIDENCE_COLUMN_TYPES\b[^=]*=\s*&(\[.*?\])\s*;", validator, re.S)
    assert constant, "Cannot find EVIDENCE_COLUMN_TYPES in validator.rs"
    expected = ast.literal_eval(constant.group(1))
    assert expected

    sql = _dbt_source("tests/gold/assert_metric_evidence_types.sql")
    required = re.search(r"\brequired_columns\s+AS\s*\((.*?)\)\s*SELECT\b", sql, re.S)
    assert required, "Cannot find required_columns in assert_metric_evidence_types.sql"
    columns = re.findall(r"\(\s*'(\w+)'\s*,\s*'([^']+)'\s*\)", required.group(1))
    assert sorted(columns) == sorted(expected)


def test_evidence_relations_match_the_analytics_registry() -> None:
    registry = (DEFINITIONS / "registry.yaml").read_text(encoding="utf-8")
    sources = yaml.load(registry, Loader=yaml.BaseLoader)["sources"]
    expected = {entry["source"]["evidence_ref"] for entry in sources}
    assert expected

    macro = _dbt_source("macros/metric_evidence_relations.sql")
    relations = re.findall(r"""\bref\(\s*['"]([^'"]+)['"]\s*\)""", macro)
    assert sorted(relations) == sorted(expected)
