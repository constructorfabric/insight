"""The live reconcile ClickHouse container sets CPU and memory requests and limits.

The stand applies this manifest. A memory limit below 2Gi sits next to the
idle resident set of ClickHouse 25.3.
"""

from __future__ import annotations

import unittest
from decimal import Decimal
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "src/ingestion/reconcile-connectors/tests/live/clickhouse.yaml"
MEMORY_LIMIT_FLOOR_BYTES = 2 * 1024 * 1024 * 1024


def _cpu_millis(value: object) -> int:
    text = str(value)
    if text.endswith("m"):
        return int(Decimal(text[:-1]))
    return int(Decimal(text) * 1000)


def _memory_bytes(value: object) -> int:
    text = str(value)
    suffixes = {
        "Ki": 1024,
        "Mi": 1024**2,
        "Gi": 1024**3,
        "Ti": 1024**4,
        "K": 1000,
        "M": 1000**2,
        "G": 1000**3,
    }
    for suffix, scale in suffixes.items():
        if text.endswith(suffix):
            return int(Decimal(text[: -len(suffix)]) * scale)
    return int(Decimal(text))


def _clickhouse_container() -> dict:
    documents = list(yaml.safe_load_all(MANIFEST.read_text(encoding="utf-8")))
    for document in documents:
        if not isinstance(document, dict) or document.get("kind") != "Deployment":
            continue
        containers = document["spec"]["template"]["spec"]["containers"]
        for container in containers:
            if container.get("name") == "clickhouse":
                return container
    raise AssertionError(f"{MANIFEST} has no clickhouse container")


class ClickhouseLiveResourceTests(unittest.TestCase):
    def test_clickhouse_container_sets_cpu_and_memory_requests_and_limits(self) -> None:
        resources = _clickhouse_container().get("resources") or {}
        requests = resources.get("requests") or {}
        limits = resources.get("limits") or {}
        for field in ("cpu", "memory"):
            self.assertIn(field, requests, f"missing resources.requests.{field}")
            self.assertIn(field, limits, f"missing resources.limits.{field}")
            self.assertTrue(str(requests[field]), f"empty resources.requests.{field}")
            self.assertTrue(str(limits[field]), f"empty resources.limits.{field}")

        self.assertGreaterEqual(
            _cpu_millis(limits["cpu"]),
            _cpu_millis(requests["cpu"]),
            "cpu limit is below the cpu request",
        )
        self.assertGreaterEqual(
            _memory_bytes(limits["memory"]),
            _memory_bytes(requests["memory"]),
            "memory limit is below the memory request",
        )
        self.assertGreaterEqual(
            _memory_bytes(limits["memory"]),
            MEMORY_LIMIT_FLOOR_BYTES,
            "memory limit is below 2Gi",
        )


if __name__ == "__main__":
    unittest.main()
