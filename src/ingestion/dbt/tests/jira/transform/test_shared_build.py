"""Every declared scenario builds in the one shared build.

When the shared build fails, each module builds alone and its scenarios can
pass. This test fails then, so a break that only the combined bronze causes
does not pass CI.
"""

from __future__ import annotations

from batch import Batch, after_cases


@after_cases
def test_the_declared_scenarios_build_together(_batch: Batch) -> None:
    failure = _batch.shared_build_failure()
    assert failure is None, f"The shared build failed; each module was then built alone:\n{failure}"
