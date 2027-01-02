"""A source-config change is classified even when the config exceeds one exec argument.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
MAX_ARG_STRLEN_BYTES = 128 * 1024
PAYLOAD_BYTES = 4 * MAX_ARG_STRLEN_BYTES
LARGE_VALUE = "x" * PAYLOAD_BYTES


def classify(current: dict, target: dict, tmp_path: Path) -> subprocess.CompletedProcess[str]:
    (tmp_path / "current.json").write_text(json.dumps(current), encoding="utf-8")
    (tmp_path / "target.json").write_text(json.dumps(target), encoding="utf-8")
    script = f"""
    export INSIGHT_NAMESPACE=example-namespace CONNECTORS_DIR="{ROOT.parent / "connectors"}" AIRBYTE_URL=http://127.0.0.1:1
    source "{ROOT}/lib/reconcile.sh"
    reconcile_classify_change "$(cat "{tmp_path / "current.json"}")" "$(cat "{tmp_path / "target.json"}")"
    """
    return subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)


@pytest.mark.parametrize(
    ("current", "target", "expected"),
    [
        pytest.param({"selection": LARGE_VALUE}, {"selection": LARGE_VALUE}, "noop", id="large-unchanged"),
        pytest.param({"selection": "{}"}, {"selection": LARGE_VALUE}, "non-breaking", id="large-changed"),
        pytest.param({"workspace": "a", "selection": LARGE_VALUE}, {"workspace": "b"}, "breaking", id="breaking"),
    ],
)
def test_a_large_source_config_is_classified(current: dict, target: dict, expected: str, tmp_path: Path) -> None:
    result = classify(current, target, tmp_path)

    assert result.returncode == 0, result.stderr[-500:]
    assert result.stdout.strip() == expected, f"should be {expected}: {result.stderr[-500:]}"
