from __future__ import annotations

import json
import os
from collections.abc import Iterator
from contextlib import ExitStack
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from pathlib import Path

import httpx
import pytest
from insight_stand import ApiClient, Manifest, PersonaSession, v3_path
from insight_stand.stand import parse_env_file

from .scoring_admin import scoring_admin

pytestmark = [
    pytest.mark.requires_v3_core,
    pytest.mark.requires_seed("admin_operator", "dev_lead"),
]

# Only the compose stand publishes ClickHouse to the runner. A test that needs
# written rows carries this mark; a test that needs none runs on every stand.
writes_rows = pytest.mark.skipif(
    not os.environ.get("INSIGHT_STAND_ENV_FILE"),
    reason="writes dataset rows into ClickHouse through the compose stand env file",
)

DATASETS = v3_path("/v1/datasets/example_lines")
METRICS = v3_path("/v1/metrics")
NOTE = "Example lines row"
NOT_VISIBLE = "the caller cannot see every person asked for"
ROWS = 101
PAGE_ROWS = 100


def _slow(session: PersonaSession) -> ApiClient:
    return ApiClient(
        base_url=session.client.base_url,
        session=session.client.session,
        timeout_s=180.0,
    )


def _clickhouse(sql: str) -> str:
    path = os.environ["INSIGHT_STAND_ENV_FILE"]
    values = parse_env_file(Path(path))
    port = values["CLICKHOUSE_HTTP_PORT"]
    user = values["CLICKHOUSE_USER"]
    password = values["CLICKHOUSE_PASSWORD"]
    response = httpx.post(
        f"http://localhost:{port}/",
        params={"user": user, "password": password},
        content=sql.encode(),
        timeout=30.0,
    )
    assert response.status_code == 200, f"{response.status_code} {response.text[:400]}"
    return response.text


def _dataset_tables() -> list[str]:
    return _clickhouse(
        "SELECT name FROM system.tables "
        "WHERE database = 'insight_datasets' AND startsWith(name, 'ds_example_lines_')"
    ).split()


def _write_lines(table: str, author: str, day: str) -> None:
    values = []

    for index in range(ROWS):
        raw = (
            json.dumps(
                {
                    "occurred_at": f"{day}T10:{index // 60:02}:{index % 60:02}Z",
                    "author": author,
                    "lines": 12,
                    "title": f"{NOTE} {index}",
                },
                separators=(",", ":"),
            )
            .replace("\\", "\\\\")
            .replace("'", "\\'")
        )
        values.append(f"(generateUUIDv4(), 'example_lines', '{raw}', now64(3))")

    _clickhouse(
        f"INSERT INTO insight_datasets.{table} (id, table_name, raw_data, received_at) VALUES "
        + ", ".join(values)
    )


def _remove_dataset(operator: ApiClient) -> None:
    removed = operator.delete(DATASETS)
    assert removed.status_code in (204, 404), removed.text[:400]
    if os.environ.get("INSIGHT_STAND_ENV_FILE"):
        assert _dataset_tables() == []


def _delete_metric(operator: ApiClient, metric_id: str) -> None:
    deleted = operator.delete(v3_path(f"/v1/metrics/{metric_id}"))
    assert deleted.status_code == 204, deleted.text[:400]


def _dataset() -> dict:
    return {
        "title": "Example lines",
        "description": "Synthetic lines for one person.",
        "fields": [
            {
                "name": "occurred_at",
                "path": "occurred_at",
                "type": "datetime",
                "role": "time",
                "default_clock": True,
            },
            {"name": "author", "path": "author", "type": "string", "person": "email"},
            {"name": "lines", "path": "lines", "type": "int"},
            {"name": "title", "path": "title", "type": "string"},
        ],
    }


def _metric() -> dict:
    return {
        "dataset": "example_lines",
        "time": {"field": "occurred_at"},
        "fields": [
            {"field": "author", "type": "string", "as_name": "author"},
            {"field": "lines", "type": "int", "agg": "sum", "as_name": "lines"},
            {"field": "title", "type": "string", "as_name": "title"},
        ],
        "group_by": ["author", "title"],
    }


def _records(metric_id: str) -> str:
    return v3_path(f"/v1/personal-metrics/{metric_id}/records")


@dataclass(frozen=True)
class PersonalLines:
    metric_id: str
    person_id: str
    day: str
    day_after: str

    def asked(self, cursor: str | None = None) -> dict:
        body = {"person_id": self.person_id, "from": self.day, "to": self.day_after}
        if cursor is not None:
            body["cursor"] = cursor
        return body


@pytest.fixture(scope="module")
def personal_metric(
    admin_operator_session: PersonaSession,
    lead_session: PersonaSession,
    stand_manifest: Manifest,
) -> Iterator[PersonalLines]:
    del stand_manifest
    operator = _slow(admin_operator_session)
    admin = scoring_admin(admin_operator_session)

    with ExitStack() as restore:
        restore.callback(_remove_dataset, operator)
        declared = operator.put(DATASETS, json_body=_dataset())
        assert declared.status_code == 200, declared.text[:400]
        ready = operator.get(DATASETS)
        assert ready.status_code == 200, ready.text[:400]

        created = operator.post(METRICS, json_body={"name": "Example lines", "body": _metric()})
        assert created.status_code == 201, created.text[:400]
        metric_id = created.json()["id"]
        restore.callback(_delete_metric, operator, metric_id)

        admin.call(
            "make_metric_personal",
            {
                "metric": metric_id,
                "settings": {
                    "person_field": "author",
                    "value_field": "lines",
                    "unit": "lines",
                    "format": "number",
                    "direction": "higher_is_better",
                    "description": "Lines in the example.",
                },
            },
        )
        admin.call("share_metric", {"metric": metric_id, "grantee": "everyone"})
        restore.callback(admin.call, "unshare_metric", {"metric": metric_id, "grantee": "everyone"})

        today = datetime.now(UTC).date()

        yield PersonalLines(
            metric_id=metric_id,
            person_id=lead_session.person.uuid,
            day=(today - timedelta(days=1)).isoformat(),
            day_after=today.isoformat(),
        )


@pytest.fixture(scope="module")
def personal_lines(
    personal_metric: PersonalLines,
    lead_session: PersonaSession,
) -> PersonalLines:
    tables = _dataset_tables()
    assert len(tables) == 1, tables
    _write_lines(tables[0], lead_session.email, personal_metric.day)

    return personal_metric


def _page(session: PersonaSession, lines: PersonalLines, cursor: str | None = None) -> dict:
    response = _slow(session).post(_records(lines.metric_id), json_body=lines.asked(cursor))
    assert response.status_code == 200, f"status={response.status_code} {response.text[:400]}"
    return response.json()


@pytest.mark.reliability
def test_a_period_with_no_record_answers_an_empty_page(
    lead_session: PersonaSession,
    personal_metric: PersonalLines,
) -> None:
    # The period ends a week before the day the other tests write, so it holds
    # no record on any stand and in any test order.
    written = datetime.fromisoformat(personal_metric.day).date()
    quiet = {
        "person_id": personal_metric.person_id,
        "from": (written - timedelta(days=8)).isoformat(),
        "to": (written - timedelta(days=7)).isoformat(),
    }

    response = _slow(lead_session).post(_records(personal_metric.metric_id), json_body=quiet)

    assert response.status_code == 200, f"status={response.status_code} {response.text[:400]}"
    page = response.json()
    assert set(page) == {"columns", "value", "rows", "next_cursor"}, page.keys()
    assert [column["key"] for column in page["columns"]] == ["time", "author", "lines", "title"]
    assert page["rows"] == [], page["rows"][:3]
    assert page["next_cursor"] is None


@writes_rows
@pytest.mark.reliability
def test_the_records_of_a_personal_metric_page_by_cursor_to_the_last_record(
    lead_session: PersonaSession,
    personal_lines: PersonalLines,
) -> None:
    first = _page(lead_session, personal_lines)

    assert set(first) == {"columns", "value", "rows", "next_cursor"}, first.keys()
    assert [column["key"] for column in first["columns"]] == ["time", "author", "lines", "title"]
    assert first["value"] == "lines"
    assert len(first["rows"]) == PAGE_ROWS, len(first["rows"])
    assert first["next_cursor"], first["next_cursor"]

    second = _page(lead_session, personal_lines, first["next_cursor"])

    assert len(second["rows"]) == ROWS - PAGE_ROWS, len(second["rows"])
    assert second["next_cursor"] is None
    rows = first["rows"] + second["rows"]
    times = [row["values"]["time"] for row in rows]
    assert times == sorted(times, reverse=True), times[:5]
    titles = {row["values"]["title"] for row in rows}
    assert titles == {f"{NOTE} {index}" for index in range(ROWS)}


@writes_rows
@pytest.mark.reliability
def test_the_records_refuse_a_cursor_they_did_not_issue(
    lead_session: PersonaSession,
    personal_lines: PersonalLines,
) -> None:
    path = _records(personal_lines.metric_id)
    client = _slow(lead_session)

    broken = client.post(path, json_body=personal_lines.asked("not-a-cursor"))
    assert broken.status_code == 400, f"status={broken.status_code} {broken.text[:400]}"

    issued = _page(lead_session, personal_lines)["next_cursor"]
    assert issued
    day_before = (datetime.fromisoformat(personal_lines.day) - timedelta(days=1)).date()
    other_window = {**personal_lines.asked(issued), "from": day_before.isoformat()}
    moved = client.post(path, json_body=other_window)
    assert moved.status_code == 400, f"status={moved.status_code} {moved.text[:400]}"


@writes_rows
@pytest.mark.requires_seed("other_tenant_lead")
@pytest.mark.security
def test_another_tenant_reads_no_record_of_this_tenant(
    other_tenant_session: PersonaSession,
    personal_lines: PersonalLines,
    stand_manifest: Manifest,
) -> None:
    assert stand_manifest.fixture("other_tenant_lead").uuid != personal_lines.person_id

    hidden = other_tenant_session.client.post(
        _records(personal_lines.metric_id),
        json_body=personal_lines.asked(),
    )

    assert hidden.status_code == 403, f"status={hidden.status_code} {hidden.text[:400]}"
    assert NOT_VISIBLE in hidden.text, hidden.text[:400]
    assert "rows" not in hidden.json(), hidden.text[:400]
