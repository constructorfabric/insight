from __future__ import annotations

import json
import sys
from pathlib import Path
from uuid import UUID

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import airbyte_sync_trigger as trigger
from test_airbyte_launch import BASE, CONNECTION, Workflow

OTHER = UUID(int=1)


def listed_job(job_id: int, connection: UUID = CONNECTION, kind: str = "sync") -> dict[str, object]:
    return {"jobId": job_id, "connectionId": str(connection), "jobType": kind, "status": "succeeded"}


def history_page(*jobs: int | dict[str, object]) -> bytes:
    return json.dumps(
        {
            "previous": "",
            "next": f"{BASE}/api/public/v1/jobs?jobType=sync&connectionId={CONNECTION}&limit=2&offset=2"
            if jobs
            else "",
            "data": [job if isinstance(job, dict) else listed_job(job) for job in jobs],
        }
    ).encode()


@pytest.mark.parametrize(
    ("page", "expected_ids"),
    [
        pytest.param(history_page(), (), id="empty"),
        pytest.param(history_page(19), (19,), id="one-job"),
        pytest.param(history_page(20, 19), (20, 19), id="two-jobs"),
    ],
)
def test_history_returns_all_listed_job_ids_in_newest_first_order(
    monkeypatch: pytest.MonkeyPatch, page: bytes, expected_ids: tuple[int, ...]
) -> None:
    monkeypatch.setattr(trigger, "request", lambda *_: page)

    assert trigger.jobs(BASE, CONNECTION, "fixture") == expected_ids


@pytest.mark.parametrize(
    "page",
    [
        pytest.param(history_page(21, 20, 19), id="three-jobs"),
        pytest.param(history_page(22, 21, 20, 19), id="four-jobs"),
        pytest.param(history_page(listed_job(19, connection=OTHER)), id="other-connection"),
        pytest.param(history_page(listed_job(20, connection=OTHER), 19), id="other-connection-newer"),
        pytest.param(history_page(20, listed_job(19, connection=OTHER)), id="other-connection-older"),
        pytest.param(history_page(listed_job(19, kind="refresh")), id="refresh-job"),
        pytest.param(history_page(listed_job(20, kind="reset"), 19), id="reset-job-newer"),
        pytest.param(history_page(20, listed_job(19, kind="reset")), id="reset-job-older"),
        pytest.param(history_page(19, 20), id="oldest-first"),
        pytest.param(history_page(20, 20), id="same-job-twice"),
    ],
)
def test_history_rejects_a_page_that_is_not_this_connections_newest_sync_jobs(
    monkeypatch: pytest.MonkeyPatch, page: bytes
) -> None:
    monkeypatch.setattr(trigger, "request", lambda *_: page)

    with pytest.raises(ValueError, match="Unexpected Airbyte sync history"):
        trigger.jobs(BASE, CONNECTION, "fixture")


def test_launch_uses_the_only_prior_job_as_its_previous_job(monkeypatch: pytest.MonkeyPatch) -> None:
    workflow = Workflow()

    def response(url: str, _token: str, body: bytes | None = None) -> bytes:
        if url.startswith(f"{BASE}/api/public/v1/jobs?"):
            return history_page(19)
        assert url == f"{BASE}/api/v1/connections/sync"
        assert body is not None and json.loads(body) == {"connectionId": str(CONNECTION)}
        return b'{"job":{"id":20}}'

    monkeypatch.setattr(trigger, "oauth_token", lambda: "fixture")
    monkeypatch.setattr(trigger, "request", response)
    result = trigger.launch(workflow, BASE, CONNECTION, 600, 1800)

    assert (result.previous_job, result.job_id) == (19, 20)
    assert workflow.value == result


def test_first_launch_recovers_its_job_when_the_sync_reply_is_lost(monkeypatch: pytest.MonkeyPatch) -> None:
    workflow = Workflow()
    history = iter((b'{"previous":"","next":"","data":[]}', history_page(19)))
    calls: list[str] = []

    def response(url: str, _token: str, body: bytes | None = None) -> bytes:
        if url.startswith(f"{BASE}/api/public/v1/jobs?"):
            calls.append("jobs")
            return next(history)
        assert url == f"{BASE}/api/v1/connections/sync"
        assert body is not None and json.loads(body) == {"connectionId": str(CONNECTION)}
        assert workflow.value is not None and workflow.value.outcome == "pending"
        calls.append("sync")
        raise TimeoutError

    monkeypatch.setattr(trigger, "oauth_token", lambda: "fixture")
    monkeypatch.setattr(trigger, "request", response)
    result = trigger.launch(workflow, BASE, CONNECTION, window=600, unreadable_window=0)

    assert (result.outcome, result.previous_job, result.job_id) == ("accepted", 0, 19)
    assert workflow.value == result
    assert calls == ["jobs", "sync", "jobs"]
