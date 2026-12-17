from __future__ import annotations

import base64
import io
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

import instance_result
import pytest
from instance_result import CHECK_FAILED, Verdict, plain_keys, verdict
from sweep import ledger

PY_DIR = Path(__file__).resolve().parents[1] / "python"
TOKEN = "ghp_exampleTokenValue0000"
CONFIG = {"credentials": {"token": TOKEN}, "org": "acme", "insight_source_id": "main"}


def answer(status: str, message: str | None = None, job_succeeded: bool = True) -> str:
    return json.dumps({"status": status, "message": message, "jobInfo": {"succeeded": job_succeeded}})


@pytest.mark.parametrize(
    ("timed_out", "body", "expected"),
    [
        (False, answer("succeeded"), Verdict(True, "")),
        (False, answer("failed", "GitHub refused the token"), Verdict(False, "GitHub refused the token")),
        (False, answer("failed"), Verdict(False, "The connection check failed.")),
        (True, "", Verdict(False, "The connection check did not finish.")),
        (False, json.dumps({"status": "pending"}), Verdict(False, "The connection check failed.")),
        (False, "not json", Verdict(False, "The connection check failed.")),
        (
            False,
            answer("failed", "Pod check-example failed to start", job_succeeded=False),
            Verdict(False, "The connection check failed."),
        ),
    ],
    ids=["passed", "failed", "failed-silently", "timeout", "unknown-status", "garbage", "job-did-not-run"],
)
def test_the_verdict_comes_from_the_check_status_not_from_the_job(
    timed_out: bool, body: str, expected: Verdict
) -> None:
    assert verdict(timed_out, body, CONFIG) == expected, f"should read: {body!r}"


@pytest.mark.parametrize(
    ("message", "reason"),
    [
        (f"401 for token {TOKEN} of org acme on source main", CHECK_FAILED),
        (f"401 for token {TOKEN[5:13]}", CHECK_FAILED),
        (f"401 for token {TOKEN[5:12]}", f"401 for token {TOKEN[5:12]}"),
        ("401 on source main\n  from the API", "401 on source main\n  from the API"),
    ],
    ids=["whole-value", "eight-characters", "seven-characters", "names-of-the-instance"],
)
def test_a_reason_is_the_message_as_it_is_or_the_fixed_reason_when_it_holds_a_piece_of_a_secret(
    message: str, reason: str
) -> None:
    assert verdict(False, answer("failed", message), CONFIG).reason == reason


PEM = "-----BEGIN KEY-----\nMIIEvQIBADANBgkq\n-----END KEY-----"
WORDS = "p@ss w0rd/x!"
SLASHED = "Zq9/xK+m2pLw"


def b64(text: str) -> str:
    return base64.b64encode(text.encode()).decode()


@pytest.mark.parametrize(
    ("config", "message", "secret"),
    [
        ({"password": "hunter2"}, "auth failed for password hunter2", "hunter2"),
        ({"api_key": 1234567890123}, "key 1234567890123 rejected", "1234567890123"),
        ({"password": WORDS}, "cannot open mongodb://user:p%40ss%20w0rd%2Fx%21@host", "p%40ss"),
        ({"password": WORDS}, "cannot open https://host/x?password=p%40ss+w0rd%2Fx%21", "p%40ss"),
        ({"password": WORDS}, "cannot open https://host/p%40ss%20w0rd/x%21", "p%40ss"),
        ({"token": 'ab"cd\\efgh12'}, 'bad token "ab\\"cd\\\\efgh12"', "efgh12"),
        ({"private_key": PEM}, json.dumps(f"bad key {PEM}"), "MIIEvQIBADANBgkq"),
        (
            {"private_key": PEM},
            "bad key -----BEGIN KEY-----\n   MIIEvQIBADANBgkq -----END KEY-----",
            "MIIEvQIBADANBgkq",
        ),
        (
            {"credentials_json": json.dumps({"private_key": "MIIEvQIBexample"})},
            "bad key MIIEvQIBexample",
            "MIIEvQIBexample",
        ),
        ({"token": "ExampleToken1"}, "x" * 990 + " ExampleToken1", "Example"),
        ({"token": "ExampleToken1"}, "basic dXNlcjpFeGFtcGxlVG9rZW4x refused", "dXNlcjpF"),
        ({"token": "Example??Token~~"}, "bearer RXhhbXBsZT8_VG9rZW5-fg refused", "RXhhbXBs"),
        ({"password": WORDS}, "cannot open https://user:p@ss%20w0rd/x!@host/db", "w0rd/x!"),
        ({"password": WORDS}, "cannot open https://host/?password=p%40ss%20w0rd%2fx%21", "w0rd%2fx"),
        ({"password": "pässwörd-12345"}, 'bad config {"password": "p\\u00E4ssw\\u00F6rd-12345"}', "rd-12345"),
        ({"token": "tok\U0001f600en-123456"}, "x tok\\ud83d\\ude00en-123456 y", "123456"),
        ({"token": "abc<def&ghi123"}, "bad token abc&lt;def&amp;ghi123", "ghi123"),
        ({"api_token": SLASHED}, "body " + json.dumps(SLASHED).replace("/", "\\/"), "m2pLw"),
        ({"a": "abcdef", "b": "defghi"}, "x abcdefghi y", "ghi"),
        ({"token": "SuperSecretToken1"}, f"GET https://host/v1/hooks/{b64('super:SuperSecretToken1')}", "U3VwZXJT"),
        ({"token": "SuperSecretToken1"}, f"header x-auth-{b64('SuperSecretToken1')} refused", "U3VwZXJT"),
        ({"token": "SuperSecretToken1"}, "bad token 5375706572536563726574546f6b656e31", "5375706572"),
        ({"token": "it's\"secret\\x1"}, "bad config {'token': 'it\\'s\"secret\\\\x1'}", "secret"),
        ({"token": "STRASSE-secret"}, "bad straße-SECRET", "SECRET"),
        ({"token": "SuperSecretToken1"}, f"basic {b64(b64('SuperSecretToken1'))}", "U3VwZXJT"),
        ({"token": "SuperSecretToken1"}, "bad token Super%2553ecretToken1", "Super%25"),
        ({"token": "SuperSecretToken1"}, "bad config {'token': 'Super\\x53ecretToken1'}", "Super"),
    ],
    ids=[
        "short",
        "number",
        "url-quoted",
        "form-quoted",
        "url-path",
        "json-escaped",
        "escaped-newlines",
        "whitespace-collapsed",
        "json-in-a-string",
        "cut-at-the-cap",
        "base64-inside-a-pair",
        "base64url",
        "requoted-url",
        "lowercase-percent",
        "uppercase-u-escape",
        "surrogate-pair",
        "html-escaped",
        "json-slash-escape",
        "overlap-chain",
        "base64-after-a-path",
        "base64-after-a-hyphen",
        "hex",
        "python-repr",
        "case-folded",
        "base64-twice",
        "percent-twice",
        "python-hex-escape",
    ],
)
def test_a_message_with_any_spelling_of_a_config_value_is_not_shown(
    config: dict[str, Any], message: str, secret: str
) -> None:
    reason = verdict(False, answer("failed", message), config).reason

    assert reason == CHECK_FAILED, f"should hide {secret!r}: {reason!r}"


@pytest.mark.parametrize(
    ("config", "message"),
    [
        ({"lookback_days": "1"}, "HTTP 401 from host 10.1.1.1"),
        ({"pin": "7"}, "pin 7 refused"),
        ({"separator": "abc"}, "abc is not a separator"),
    ],
    ids=["one-digit", "one-character", "three-characters"],
)
def test_a_value_shorter_than_the_minimum_leaves_the_message_as_it_is(config: dict[str, Any], message: str) -> None:
    assert verdict(False, answer("failed", message), config).reason == message


API_TOKEN = "s3cr3t-T0k3n-value"
JIRA_CONFIG = {
    "api_token": API_TOKEN,
    "jira_base_url": "https://example.atlassian.net",
    "email": "user@example.com",
    "start_date": "2024-01-01",
    "project_keys": ["PROJ"],
    "page_size": 1000,
}
JIRA_SPEC = {
    "connectionSpecification": {
        "properties": {
            "api_token": {"type": "string", "airbyte_secret": True},
            "jira_base_url": {"type": "string"},
            "email": {"type": "string"},
            "start_date": {"type": "string"},
            "project_keys": {"type": "array", "items": {"type": "string"}},
            "page_size": {"type": "integer"},
        }
    }
}
JIRA_PLAIN_KEYS = plain_keys(json.dumps(JIRA_SPEC))
START_CURSOR = base64.urlsafe_b64encode(json.dumps({"start": "2024-01-01"}).encode()).decode().rstrip("=")


@pytest.mark.parametrize(
    "message",
    [
        "User user@example.com does not have permission Browse Projects",
        "Config validation error: 'PROJ' is not a valid project key",
        "401 Client Error: Unauthorized for url: https://example.atlassian.net/rest/api/3/myself",
        f"500 Server Error for url: https://example.atlassian.net/rest/api/3/search/{START_CURSOR}",
        "Rate limit exceeded: 1000 requests per hour",
    ],
    ids=["word-inside-a-word", "quoted-value", "url", "base64-of-a-plain-value", "number"],
)
def test_a_message_that_holds_only_plain_values_is_shown_as_it_is(message: str) -> None:
    reason = verdict(False, answer("failed", message), JIRA_CONFIG, JIRA_PLAIN_KEYS).reason

    assert reason == message


@pytest.mark.parametrize(
    "message",
    [
        f"401 for token {API_TOKEN} of user@example.com",
        f"401 for token x{API_TOKEN}x of PROJ",
        f"401 for {API_TOKEN.upper()}",
        f"GET https://example.atlassian.net/v1/{b64('user@example.com:' + API_TOKEN)}",
    ],
    ids=["plain-text", "inside-a-word", "other-case", "base64-after-a-path"],
)
def test_a_secret_field_value_is_found_wherever_it_occurs(message: str) -> None:
    assert verdict(False, answer("failed", message), JIRA_CONFIG, JIRA_PLAIN_KEYS).reason == CHECK_FAILED


SECRET = "Zx9-fixture-secret"


def spec_of(**fields: Any) -> str:
    return json.dumps({"connectionSpecification": {"properties": fields}})


@pytest.mark.parametrize(
    "value", [{"org": SECRET}, [SECRET], json.dumps({"org": SECRET})], ids=["object", "array", "json-string"]
)
def test_each_value_inside_a_secret_field_is_a_secret(value: Any) -> None:
    keys = plain_keys(spec_of(org={"type": "string"}, credential={"airbyte_secret": True}))
    config = {"org": "example-org", "credential": value}

    assert verdict(False, answer("failed", f"{SECRET} refused"), config, keys).reason == CHECK_FAILED
    assert verdict(False, answer("failed", "refused for example-org"), config, keys).reason == "refused for example-org"


@pytest.mark.parametrize(
    ("spec", "config", "reason"),
    [
        (spec_of(), {"org": "example-org", "token": SECRET}, CHECK_FAILED),
        (spec_of(org={}, token={}), {"org": "example-org", "token": SECRET}, CHECK_FAILED),
        (
            spec_of(org={}, token={"airbyte_secret": True}),
            {"org": "example-org", "renamed_token": SECRET},
            "refused for example-org",
        ),
        (
            spec_of(
                org={},
                a={"oneOf": [{"properties": {"token": {}}}, {"properties": {"token": {"airbyte_secret": True}}}]},
            ),
            {"org": "example-org", "a": {"token": SECRET}},
            "refused for example-org",
        ),
    ],
    ids=["no-field", "no-secret-field", "key-the-spec-does-not-list", "a-secret-mark-wins-over-a-plain-listing"],
)
def test_a_value_the_spec_does_not_call_plain_is_a_secret(spec: str, config: dict[str, Any], reason: str) -> None:
    keys = plain_keys(spec)

    assert verdict(False, answer("failed", f"{SECRET} refused"), config, keys).reason == CHECK_FAILED
    assert verdict(False, answer("failed", "refused for example-org"), config, keys).reason == reason


NESTED_SPEC = {
    "connectionSpecification": {
        "properties": {
            "org": {"type": "string"},
            "credentials": {
                "oneOf": [
                    {"properties": {"auth_type": {"const": "token"}, "access_token": {"airbyte_secret": True}}},
                    {"properties": {"auth_type": {"const": "app"}, "private_key": {"airbyte_secret": True}}},
                ]
            },
        }
    }
}
NESTED_CONFIG = {"org": "example-org", "credentials": {"auth_type": "token", "access_token": "fixture-access-token"}}


@pytest.mark.parametrize(
    ("spec", "reason"),
    [
        (json.dumps(NESTED_SPEC), "token of example-org refused"),
        ("", CHECK_FAILED),
        (json.dumps({"message": "Internal Server Error"}), CHECK_FAILED),
        (json.dumps({"connectionSpecification": None}), CHECK_FAILED),
    ],
    ids=["nested-secret-field", "no-spec", "error-answer", "null-spec"],
)
def test_the_spec_of_the_definition_names_the_secret_values_and_without_it_every_value_is_one(
    spec: str, reason: str, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    (tmp_path / "config.json").write_text(json.dumps(NESTED_CONFIG))
    (tmp_path / "spec.json").write_text(spec)
    monkeypatch.setattr("sys.stdin", io.StringIO(answer("failed", "token of example-org refused")))
    files = ["--config-file", str(tmp_path / "config.json"), "--spec-file", str(tmp_path / "spec.json")]

    assert instance_result.main(["verdict", *files]) == 0
    assert capsys.readouterr().out == f"failed\t{reason}\n"


@pytest.mark.parametrize(
    ("timed_out", "body", "config"),
    [
        (True, "", {"mode": "The connection check did not finish."}),
        (False, answer("failed"), {"mode": "The connection check failed."}),
    ],
    ids=["timeout", "failed-silently"],
)
def test_a_fixed_reason_is_never_compared_with_the_config(timed_out: bool, body: str, config: dict[str, Any]) -> None:
    assert verdict(timed_out, body, config).reason == config["mode"]


def test_a_config_value_nested_past_the_recursion_limit_leaves_the_verdict_readable() -> None:
    nested = "[" * 100_000

    assert verdict(False, answer("failed", "GitHub refused the token"), {"token": nested}) == Verdict(
        False, "GitHub refused the token"
    )


@pytest.mark.parametrize(
    ("message", "reason"),
    [
        (f"401 for {TOKEN[:5]}\0{TOKEN[5:12]}", CHECK_FAILED),
        ("401 for\0 example-org", "401 for example-org"),
        ("  401 for example-org \n\n", "401 for example-org"),
    ],
    ids=["nul-joins-a-piece", "nul-dropped", "outer-whitespace-dropped"],
)
def test_the_reason_is_the_text_that_was_checked_as_the_shell_and_the_ledger_keep_it(
    message: str, reason: str, tmp_path: Path
) -> None:
    (tmp_path / "config.json").write_text(json.dumps(CONFIG))
    (tmp_path / "spec.json").write_text("")
    (tmp_path / "answer.json").write_text(answer("failed", message))
    script = f"""
    verdict="$(python3 {PY_DIR / "instance_result.py"} verdict --config-file {tmp_path / "config.json"} \\
      --spec-file {tmp_path / "spec.json"} < {tmp_path / "answer.json"})"
    printf '%s' "$verdict"
    """
    env = {**os.environ, "PATH": f"{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}"}

    result = subprocess.run(["bash", "-c", script], env=env, capture_output=True, text=True, check=False)

    assert result.stdout == f"failed\t{reason}", result.stderr
    assert verdict(False, answer("failed", message), CONFIG).reason == reason


def test_a_reason_is_cut_to_what_the_portal_shows() -> None:
    reason = verdict(False, answer("failed", "x" * 5000), CONFIG).reason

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
        (
            "provisioning_failed",
            "",
            "connector.check_failed",
            "The connection check passed, but the connector could not be set up. Insight tries again within 15 minutes.",
        ),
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
