"""The real catalogue folds a call with real path values onto its own operation."""

from __future__ import annotations

from api import operations
from insight_stand import coverage

_STAND_INS = {value for name, value in vars(operations).items() if name.startswith("SOME_")}


def _with_real_values(path: str) -> str:
    segments = path.split("/")
    return "/".join(f"{s}-real" if s in _STAND_INS else s for s in segments)


def test_a_call_with_real_path_values_counts_against_its_catalogued_operation() -> None:
    catalogue = [
        coverage.Operation(method=op.method, path=op.path, template=op.template)
        for op in operations.ALL_OPERATIONS
    ]

    unfolded = []
    for op in catalogue:
        call = {f"{op.method} {_with_real_values(op.path)}": {200}}
        if list(coverage.fold_onto_catalogue(call, catalogue)) != [op.key]:
            unfolded.append(op.label)

    assert not unfolded, f"should fold onto their own template: {unfolded}"
