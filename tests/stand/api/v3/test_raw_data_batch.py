from __future__ import annotations

from collections.abc import Iterator
from typing import Final

import pytest
from insight_stand import ApiClient, PersonaSession, v3_path

from .. import scratch

pytestmark = [
    pytest.mark.requires_v3_core,
    pytest.mark.requires_seed("admin_operator"),
]

BATCH: Final[str] = v3_path("/v1/raw-data/batch")
BATCH_BODY_CAP_BYTES: Final[int] = 8 * 1024 * 1024


def _dataset_path(name: str) -> str:
    return v3_path(f"/v1/datasets/{name}")


@pytest.fixture
def dataset(admin_operator_session: PersonaSession) -> Iterator[str]:
    operator = admin_operator_session.client
    name = scratch.scratch_name("batch")
    declared = operator.put(
        _dataset_path(name),
        json_body={
            "title": "Example batch",
            "fields": [{"name": "n", "path": "n", "type": "int"}],
        },
    )
    assert declared.status_code == 200, declared.text[:400]
    try:
        yield name
    finally:
        removed = operator.delete(_dataset_path(name))
        assert removed.status_code in (204, 404), removed.text[:400]


def _send(client: ApiClient, dataset: str, keys: list[str]) -> dict[str, int]:
    records = [{"key": key, "raw_data": {"n": index}} for index, key in enumerate(keys)]
    response = client.post(BATCH, params={"dataset": dataset}, json_body=records)
    assert response.status_code == 200, f"status={response.status_code} {response.text[:400]}"
    return response.json()


@pytest.mark.reliability
def test_a_retried_batch_stores_nothing_twice(
    admin_operator_session: PersonaSession, dataset: str
) -> None:
    operator = admin_operator_session.client

    first = _send(operator, dataset, ["a", "b", "c"])
    retried = _send(operator, dataset, ["a", "b", "c"])
    overlapping = _send(operator, dataset, ["c", "d"])
    page = operator.get(_dataset_path(dataset) + "/records")

    assert first == {"received": 3, "stored": 3, "duplicates": 0}
    assert retried == {"received": 3, "stored": 0, "duplicates": 3}
    assert overlapping == {"received": 2, "stored": 1, "duplicates": 1}
    assert page.status_code == 200, page.text[:400]
    assert page.json()["total"] == 4, page.text[:400]


@pytest.mark.reliability
def test_the_service_answers_a_batch_over_its_body_cap(
    admin_operator_session: PersonaSession, dataset: str
) -> None:
    response = admin_operator_session.client.post(
        BATCH,
        params={"dataset": dataset},
        content=" " * (BATCH_BODY_CAP_BYTES + 1),
        headers={"Content-Type": "application/json"},
    )

    assert response.status_code == 413, response.text[:400]
    assert response.headers["content-type"].startswith("application/problem+json"), response.headers
