from __future__ import annotations

import io
import json
from typing import Any

import instance_result
import pytest
from instance_result import Verdict, verdict
from sweep import ledger

TOKEN = "ghp_exampleTokenValue0000"
CONFIG = {"credentials": {"token": TOKEN}, "org": "acme", "insight_source_id": "main"}


def answer(status: str, message: str | None = None) -> str:
    return json.dumps({"status": status, "message": message, "jobInfo": {"succeeded": True}})


@pytest.mark.parametrize(
    ("http_status", "timed_out", "body", "expected"),
    [
        (200, False, answer("succeeded"), Verdict(True, "")),
        (200, False, answer("failed", "GitHub refused the token"), Verdict(False, "GitHub refused the token")),
        (200, False, answer("failed"), Verdict(False, "The check failed.")),
        (0, True, "", Verdict(False, "The check did not finish")),
        (422, False, json.dumps({"message": "token is required"}), Verdict(False, "token is required")),
        (500, False, "upstream error", Verdict(False, "The check did not run: Airbyte answered HTTP 500.")),
        (200, False, json.dumps({"status": "pending"}), Verdict(False, "The check answer is unreadable.")),
        (200, False, "not json", Verdict(False, "The check answer is unreadable.")),
    ],
    ids=["passed", "failed", "failed-silently", "timeout", "refused", "server-error", "unknown-status", "garbage"],
)
def test_the_verdict_comes_from_the_check_status_not_from_the_job(
    http_status: int, timed_out: bool, body: str, expected: Verdict
) -> None:
    assert verdict(http_status, timed_out, body, CONFIG) == expected, f"should read: {body!r}"


def test_a_reason_never_carries_a_config_value_of_the_instance() -> None:
    body = answer("failed", f"401 for token {TOKEN} of org acme")

    assert verdict(200, False, body, CONFIG).reason == "401 for token *** of org acme"


def test_a_reason_is_cut_to_what_the_portal_shows() -> None:
    reason = verdict(200, False, answer("failed", "x" * 5000), CONFIG).reason

    assert len(reason) == instance_result.REASON_MAX_CHARS


def run(argv: list[str], stdin: str, monkeypatch: pytest.MonkeyPatch) -> tuple[int, list[dict[str, Any]]]:
    rows: list[dict[str, Any]] = []
    monkeypatch.setattr(ledger.Ledger, "from_env", classmethod(lambda cls: cls("http://ch.example.test", "u", "p")))
    monkeypatch.setattr(ledger.Ledger, "insert", lambda self, batch: rows.extend(batch) or len(rows))
    monkeypatch.setattr("sys.stdin", io.StringIO(stdin))
    return instance_result.main(argv), rows


IDENTITY = ["--connector", "github", "--source-id", "main", "--tenant", "11111111-1111-4111-8111-111111111111"]


@pytest.mark.parametrize(
    ("outcome", "stdin", "event", "reason"),
    [
        ("configured", "", "connector.configured", ""),
        ("check_failed", "GitHub refused the token", "connector.check_failed", "GitHub refused the token"),
        ("provisioning_failed", "", "connector.check_failed", instance_result.PROVISIONING_FAILED),
    ],
)
def test_a_run_records_one_result_with_the_revision_it_read(
    outcome: str, stdin: str, event: str, reason: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    code, rows = run(["record", *IDENTITY, "--revision", "4711", "--outcome", outcome], stdin, monkeypatch)

    assert code == 0
    (row,) = rows
    assert row["event"] == event
    assert row["secret_revision"] == "4711"
    assert row["reason"] == reason
    assert (row["connector"], row["source_id"], row["insight_tenant_id"]) == (
        "github",
        "main",
        "11111111-1111-4111-8111-111111111111",
    )
    assert row["tick_id"] == "", "a result joins no sealed tick, so the configured set never lists it twice"


def test_a_result_the_ledger_refuses_fails_the_record(monkeypatch: pytest.MonkeyPatch) -> None:
    def refuse(self: ledger.Ledger, batch: list[dict[str, Any]]) -> int:
        raise ledger.LedgerError("ClickHouse unreachable")

    monkeypatch.setattr(ledger.Ledger, "from_env", classmethod(lambda cls: cls("http://ch.example.test", "u", "p")))
    monkeypatch.setattr(ledger.Ledger, "insert", refuse)
    monkeypatch.setattr("sys.stdin", io.StringIO(""))

    assert instance_result.main(["record", *IDENTITY, "--revision", "1", "--outcome", "configured"]) == 1
