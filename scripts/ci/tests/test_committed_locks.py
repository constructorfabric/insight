from __future__ import annotations

import subprocess
import unittest
from pathlib import Path

_REPO = Path(__file__).resolve().parents[3]


def _locks() -> tuple[Path, ...]:
    listed = subprocess.check_output(["git", "ls-files", "-z", "--", "*uv.lock"], cwd=_REPO)
    locks = tuple(sorted(_REPO / path.decode() for path in listed.split(b"\0") if path))
    if not locks:
        raise AssertionError("git tracks no uv.lock file")
    return locks


class CommittedLockTests(unittest.TestCase):
    def test_no_committed_lock_pins_the_orjson_distribution(self) -> None:
        for lock in _locks():
            text = f"\n{lock.read_text()}"
            if '\nname = "orjson"\n' in text:
                self.fail(f"{lock} still pins orjson")

    def test_airbyte_cdk_locks_pin_meteorjson(self) -> None:
        found = False
        for lock in _locks():
            text = f"\n{lock.read_text()}"
            if '\nname = "airbyte-cdk"\n' not in text:
                continue
            found = True
            if '\nname = "meteorjson"\n' not in text:
                self.fail(f"{lock} does not pin meteorjson")
        self.assertTrue(found, "no committed lock pins airbyte-cdk")
