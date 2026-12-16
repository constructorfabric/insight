"""Which dbt results become findings, at what level, and how the run reports itself.

Only quality-tagged test nodes emit; a pass is informational, anything else
warns — through the shared envelope, so the collector parses findings like
every other line. One run line follows, failed when dbt or a check broke.

Run: pytest src/ingestion/scripts/tests
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parent.parent

PASS = {"unique_id": "test.ingestion.dq_pass", "status": "pass", "failures": 0, "execution_time": 0.5}
FAIL = {"unique_id": "test.ingestion.dq_fail", "status": "warn", "failures": 3, "execution_time": 1.0}
ERRORED = {"unique_id": "test.ingestion.dq_fail", "status": "error", "failures": None}
UNTAGGED = {"unique_id": "test.ingestion.untagged", "status": "fail", "failures": 9}
MODEL = {"unique_id": "model.ingestion.some_model", "status": "success"}

MANIFEST = {
    "nodes": {
        "test.ingestion.dq_pass": {
            "resource_type": "test",
            "name": "dq_pass",
            "tags": ["data_quality"],
            "config": {"severity": "warn", "meta": {"title": "Pass check", "domain": "git"}},
        },
        "test.ingestion.dq_fail": {
            "resource_type": "test",
            "name": "dq_fail",
            "tags": ["connector_quality"],
            "config": {"severity": "warn", "meta": {"tier": "error"}},
        },
        "test.ingestion.untagged": {"resource_type": "test", "name": "untagged", "tags": []},
        "model.ingestion.some_model": {"resource_type": "model", "name": "some_model"},
    }
}

POST_SYNC = ["--scope", "post_sync", "--connector", "example"]


def emit(tmp_path: Path, args: list[str], results: list[dict] | None) -> list[dict]:
    if results is not None:
        target = tmp_path / "target"
        target.mkdir()
        run_results = {"metadata": {"invocation_id": "run-under-test"}, "results": results}
        (target / "run_results.json").write_text(json.dumps(run_results))
        (target / "manifest.json").write_text(json.dumps(MANIFEST))

    completed = subprocess.run(
        [sys.executable, str(SCRIPTS / "data_quality_findings.py"), *args],
        cwd=tmp_path,
        env={**os.environ, "INSIGHT_LOG_LEVEL": "warn"},
        capture_output=True,
        text=True,
        check=True,
    )
    return [json.loads(line) for line in completed.stderr.splitlines() if line]


def by_event(lines: list[dict], event: str) -> list[dict]:
    return [line for line in lines if line["fields"].get("event") == event]


def test_only_tagged_test_nodes_emit_and_status_picks_the_level(tmp_path) -> None:
    lines = emit(tmp_path, [*POST_SYNC, "--dbt-exit-code", "0"], [PASS, FAIL, UNTAGGED, MODEL])

    by_check = {line["fields"]["check_id"]: line for line in by_event(lines, "data_quality_finding")}
    assert set(by_check) == {"dq_pass", "dq_fail"}

    assert by_check["dq_pass"]["level"] == "INFO"
    assert by_check["dq_fail"]["level"] == "WARN"
    assert by_check["dq_fail"]["fields"]["rows_violating"] == 3
    assert by_check["dq_fail"]["fields"]["tier"] == "error"
    for line in lines:
        assert set(line) == {"timestamp", "level", "fields", "target"}
        assert line["fields"]["run_id"] == "run-under-test"
        assert line["fields"]["scope"] == "post_sync"
        assert line["fields"]["connector"] == "example"


def test_passes_survive_a_quieter_install_level_so_alerts_can_resolve(tmp_path) -> None:
    lines = emit(tmp_path, [*POST_SYNC, "--dbt-exit-code", "0"], [PASS])

    assert [line["fields"]["check_id"] for line in by_event(lines, "data_quality_finding")] == ["dq_pass"]
    assert [line["fields"]["failed"] for line in by_event(lines, "data_quality_run")] == [0]


@pytest.mark.parametrize(
    ("exit_code", "results", "failed"),
    [(0, [PASS, FAIL], 0), (1, [PASS, FAIL], 1), (1, [PASS, ERRORED], 1), (2, None, 1)],
    ids=["findings-only", "dbt-nonzero", "check-errored", "no-artifacts"],
)
def test_run_line_fails_only_on_an_operational_problem(tmp_path, exit_code, results, failed) -> None:
    lines = emit(tmp_path, ["--scope", "scheduled", "--dbt-exit-code", str(exit_code)], results)

    runs = by_event(lines, "data_quality_run")
    assert len(runs) == 1, f"expected one run line: {lines!r}"
    assert runs[0]["fields"]["failed"] == failed, f"wrong outcome for exit {exit_code}: {runs[0]!r}"
    assert runs[0]["fields"]["scope"] == "scheduled"
    assert runs[0]["level"] == ("ERROR" if failed else "INFO")


sys.path.insert(0, str(SCRIPTS))

import data_quality_findings as dqf  # noqa: E402
import insight_logging  # noqa: E402
from audit_tenants import AuditReadError, Connection, HttpAuditReader, parse_relation  # noqa: E402

TENANT_INSTALL = "00000000-0000-4000-8000-00000000000a"
TENANT_OTHER = "00000000-0000-4000-8000-00000000000b"
TENANTS = dqf.Tenants(TENANT_INSTALL, (TENANT_INSTALL, TENANT_OTHER))
AUDIT = "`dbt_test__audit`.`dq_fail`"
FAIL_WITH_AUDIT = {**FAIL, "relation_name": AUDIT}


class FakeReader:
    def __init__(self, answer: dict[str, int] | None | Exception) -> None:
        self.answer = answer
        self.asked: list[str] = []

    def rows_by_tenant(self, relation: str) -> dict[str, int] | None:
        self.asked.append(relation)
        if isinstance(self.answer, Exception):
            raise self.answer
        return self.answer


def emit_in_process(
    capsys, reader: FakeReader, results: list[dict], tenants: dqf.Tenants = TENANTS
) -> tuple[int, list[dict]]:
    log = insight_logging.configure("dbt")
    invocation = dqf.Invocation(scope=dqf.Scope.SCHEDULED, connector="", dbt_exit_code=0)
    run_results = {"metadata": {"invocation_id": "run-under-test"}, "results": results}
    errored = dqf.emit_findings(log, invocation, run_results, MANIFEST["nodes"], reader, tenants)
    lines = [json.loads(line) for line in capsys.readouterr().err.splitlines() if line]
    return errored, lines


def test_failed_rows_of_two_tenants_give_one_finding_per_tenant(capsys) -> None:
    reader = FakeReader({TENANT_INSTALL: 2, TENANT_OTHER: 1})

    errored, lines = emit_in_process(capsys, reader, [FAIL_WITH_AUDIT])

    findings = {line["fields"]["tenant_id"]: line["fields"] for line in by_event(lines, "data_quality_finding")}
    assert errored == 0
    assert reader.asked == [AUDIT]
    assert {tenant: f["rows_violating"] for tenant, f in findings.items()} == {TENANT_INSTALL: 2, TENANT_OTHER: 1}
    assert all(f["check_id"] == "dq_fail" and f["status"] == "warn" for f in findings.values())


@pytest.mark.parametrize(("failing", "clean"), [(TENANT_OTHER, TENANT_INSTALL), (TENANT_INSTALL, TENANT_OTHER)])
def test_a_tenant_without_failed_rows_gets_a_passing_finding_so_its_alert_resolves(capsys, failing, clean) -> None:
    _, lines = emit_in_process(capsys, FakeReader({failing: 3}), [FAIL_WITH_AUDIT])

    findings = {line["fields"]["tenant_id"]: line for line in by_event(lines, "data_quality_finding")}
    assert set(findings) == {TENANT_INSTALL, TENANT_OTHER}
    assert findings[failing]["fields"]["rows_violating"] == 3
    assert findings[clean]["fields"]["rows_violating"] == 0
    assert findings[clean]["fields"]["status"] == "pass"
    assert findings[clean]["level"] == "INFO"


def test_a_passing_check_resolves_every_tenant_of_the_install(capsys) -> None:
    reader = FakeReader({TENANT_OTHER: 9})

    _, lines = emit_in_process(capsys, reader, [PASS])

    findings = by_event(lines, "data_quality_finding")
    assert reader.asked == []
    assert [(f["fields"]["tenant_id"], f["fields"]["status"]) for f in findings] == [
        (TENANT_INSTALL, "pass"),
        (TENANT_OTHER, "pass"),
    ]


@pytest.mark.parametrize(
    ("answer", "results"),
    [(None, [FAIL_WITH_AUDIT]), ({}, [FAIL_WITH_AUDIT]), ({TENANT_OTHER: 9}, [FAIL])],
    ids=["no-tenant-column", "empty-audit", "no-audit-relation"],
)
def test_a_check_that_cannot_split_reports_the_install_tenant(capsys, answer, results) -> None:
    errored, lines = emit_in_process(capsys, FakeReader(answer), results)

    findings = by_event(lines, "data_quality_finding")
    assert errored == 0
    assert [f["fields"]["tenant_id"] for f in findings] == [TENANT_INSTALL], (
        f"should name the install only: {findings!r}"
    )
    assert findings[0]["fields"]["rows_violating"] == results[0]["failures"]


def test_an_unreadable_audit_relation_fails_the_run_and_names_the_install_tenant(capsys) -> None:
    errored, lines = emit_in_process(capsys, FakeReader(AuditReadError("down")), [FAIL_WITH_AUDIT])

    findings = by_event(lines, "data_quality_finding")
    assert errored == 1
    assert [(f["fields"]["tenant_id"], f["fields"]["rows_violating"]) for f in findings] == [(TENANT_INSTALL, 3)]


def test_rows_without_a_tenant_value_belong_to_the_install_tenant() -> None:
    shares = dqf.split_by_tenant("warn", 4, {"": 1, TENANT_INSTALL: 2, TENANT_OTHER: 1}, TENANTS)

    assert shares == [dqf.TenantRows(TENANT_INSTALL, 3, "warn"), dqf.TenantRows(TENANT_OTHER, 1, "warn")]


class _Response:
    def __init__(self, body: str) -> None:
        self.body = body

    def __enter__(self) -> _Response:
        return self

    def __exit__(self, *_: object) -> None:
        return None

    def read(self) -> bytes:
        return self.body.encode()


def test_the_reader_groups_the_audit_rows_by_tenant() -> None:
    sent: list[tuple[str, str]] = []
    answers = iter(["1\t1\n", f"{TENANT_INSTALL}\t2\n{TENANT_OTHER}\t1\n"])

    def urlopen(request, timeout):
        sent.append((request.full_url, request.data.decode()))
        return _Response(next(answers))

    reader = HttpAuditReader(Connection("ch.example.test", 8123, "user", "secret"), urlopen=urlopen)

    assert reader.rows_by_tenant(AUDIT) == {TENANT_INSTALL: 2, TENANT_OTHER: 1}
    assert "param_table=dq_fail" in sent[0][0]
    assert "GROUP BY 1" in sent[1][1] and "`dbt_test__audit`.`dq_fail`" in sent[1][1]


def _reader_answering(body: str) -> HttpAuditReader:
    return HttpAuditReader(
        Connection("ch.example.test", 8123, "user", "secret"), urlopen=lambda *_a, **_k: _Response(body)
    )


def test_the_reader_reports_a_relation_without_the_tenant_column() -> None:
    assert _reader_answering("1\t0\n").rows_by_tenant(AUDIT) is None


def test_a_missing_audit_relation_is_a_read_failure_not_a_relation_without_tenants() -> None:
    with pytest.raises(AuditReadError, match="does not exist"):
        _reader_answering("0\t0\n").rows_by_tenant(AUDIT)


@pytest.mark.parametrize("relation", ["dbt_test__audit", "a.b; DROP TABLE x", "`a`.`b`.`c`"])
def test_a_relation_name_that_is_not_database_dot_table_is_refused(relation) -> None:
    with pytest.raises(AuditReadError):
        parse_relation(relation)


@pytest.mark.parametrize("value", ["not json", '{"a": 1}', '["not-a-uuid"]'])
def test_a_bad_tenant_list_fails_the_run_line_and_writes_no_finding(tmp_path, monkeypatch, value) -> None:
    monkeypatch.setenv("INSIGHT_TENANTS", value)

    lines = emit(tmp_path, [*POST_SYNC, "--dbt-exit-code", "0"], [PASS])

    assert by_event(lines, "data_quality_finding") == []
    assert [line["fields"]["failed"] for line in by_event(lines, "data_quality_run")] == [1], f"should refuse {value!r}"


def test_the_tenant_list_from_the_chart_reaches_the_findings(tmp_path, monkeypatch) -> None:
    monkeypatch.setenv("INSIGHT_TENANT_ID", TENANT_INSTALL)
    monkeypatch.setenv("INSIGHT_TENANTS", json.dumps([TENANT_OTHER, TENANT_INSTALL]))

    lines = emit(tmp_path, [*POST_SYNC, "--dbt-exit-code", "0"], [PASS])

    assert [f["fields"]["tenant_id"] for f in by_event(lines, "data_quality_finding")] == [TENANT_INSTALL, TENANT_OTHER]
