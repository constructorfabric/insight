from __future__ import annotations

import base64
import io
import json
from pathlib import Path
from typing import Any

import instance_result
import pytest
from instance_result import REDACTED, Verdict, plain_keys, verdict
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


def test_a_reason_hides_every_config_value_and_keeps_the_names_of_the_instance() -> None:
    body = answer("failed", f"401 for token {TOKEN} of org acme on source main")

    assert verdict(200, False, body, CONFIG).reason == "401 for token *** of org *** on source main"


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
    ],
)
def test_a_reason_carries_no_spelling_of_a_config_value(config: dict[str, Any], message: str, secret: str) -> None:
    reason = verdict(200, False, answer("failed", message), config).reason

    assert secret not in reason, f"should hide {secret!r}: {reason!r}"


@pytest.mark.parametrize(
    "message",
    [
        f"GET https://host/v1/hooks/{b64('super:SuperSecretToken1')}",
        "bad token 5375706572536563726574546f6b656e31",
        "bad config {'token': 'Super\\x53ecretToken1'}",
        f"basic {b64(b64('SuperSecretToken1'))}",
        "bad token Super%2553ecretToken1",
    ],
    ids=["base64-after-a-path", "hex", "python-repr", "base64-twice", "percent-twice"],
)
def test_a_message_with_a_value_that_only_a_decoding_shows_is_not_shown(message: str) -> None:
    reason = verdict(200, False, answer("failed", message), {"token": "SuperSecretToken1"}).reason

    assert reason == instance_result.CREDENTIAL_IN_MESSAGE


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
    assert verdict(200, False, answer("failed", message), config).reason == message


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
    reason = verdict(200, False, answer("failed", message), JIRA_CONFIG, JIRA_PLAIN_KEYS).reason

    assert reason == message


@pytest.mark.parametrize(
    ("message", "reason"),
    [
        (f"401 for token {API_TOKEN} of user@example.com", "401 for token *** of user@example.com"),
        (f"401 for token x{API_TOKEN}x of PROJ", "401 for token x***x of PROJ"),
        (f"401 for {API_TOKEN.upper()}", "401 for ***"),
        (
            f"GET https://example.atlassian.net/v1/{b64('user@example.com:' + API_TOKEN)}",
            instance_result.CREDENTIAL_IN_MESSAGE,
        ),
    ],
    ids=["plain-text", "inside-a-word", "other-case", "base64-after-a-path"],
)
def test_a_secret_field_value_is_hidden_wherever_it_occurs(message: str, reason: str) -> None:
    assert verdict(200, False, answer("failed", message), JIRA_CONFIG, JIRA_PLAIN_KEYS).reason == reason


SECRET = "Zx9-example-secret"


def spec_of(**fields: Any) -> str:
    return json.dumps({"connectionSpecification": {"properties": fields}})


@pytest.mark.parametrize(
    ("field", "value"),
    [
        ({"type": "array", "items": {"type": "string", "airbyte_secret": True}}, [SECRET]),
        ({"oneOf": [{"type": "string", "airbyte_secret": True}, {"type": "object"}]}, SECRET),
        ({"anyOf": [{"type": "string", "airbyte_secret": True}, {"type": "null"}]}, SECRET),
        ({"allOf": [{"airbyte_secret": True}]}, SECRET),
        ({"type": "string", "airbyte_secret": "true"}, SECRET),
        ({"type": "string", "airbyte_secret": False}, SECRET),
        ({"airbyte_secret": True}, {"org": SECRET}),
        ({"airbyte_secret": True}, [SECRET]),
        ({"airbyte_secret": True}, json.dumps({"org": SECRET})),
    ],
    ids=[
        "items",
        "one-of-branch",
        "any-of-branch",
        "all-of-branch",
        "mark-of-another-type",
        "mark-set-false",
        "object-under-the-mark",
        "array-under-the-mark",
        "json-string-under-the-mark",
    ],
)
def test_a_value_the_spec_marks_airbyte_secret_is_hidden_as_airbyte_masks_it(field: dict[str, Any], value: Any) -> None:
    keys = plain_keys(spec_of(org={"type": "string"}, credential=field))
    body = answer("failed", f"{SECRET} refused for example-org")

    assert verdict(200, False, body, {"org": "example-org", "credential": value}, keys).reason == (
        "*** refused for example-org"
    )


@pytest.mark.parametrize(
    ("spec", "config", "reason"),
    [
        (json.dumps({"connectionSpecification": {}}), {"org": "example-org", "token": SECRET}, "*** refused for ***"),
        (spec_of(org={}, token={}), {"org": "example-org", "token": SECRET}, "*** refused for ***"),
        (
            spec_of(org={}, token={"airbyte_secret": True}),
            {"org": "example-org", "renamed_token": SECRET},
            "*** refused for example-org",
        ),
    ],
    ids=["no-field", "no-secret-field", "key-the-spec-does-not-list"],
)
def test_a_value_the_spec_does_not_call_plain_is_hidden(spec: str, config: dict[str, Any], reason: str) -> None:
    body = answer("failed", f"{SECRET} refused for example-org")

    assert verdict(200, False, body, config, plain_keys(spec)).reason == reason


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
NESTED_CONFIG = {"org": "example-org", "credentials": {"auth_type": "token", "access_token": "example-access-token"}}


@pytest.mark.parametrize(
    ("spec", "reason"),
    [
        (json.dumps(NESTED_SPEC), "token *** of example-org refused"),
        ("", "*** *** of *** refused"),
        (json.dumps({"message": "Internal Server Error"}), "*** *** of *** refused"),
        (json.dumps({"connectionSpecification": None}), "*** *** of *** refused"),
    ],
    ids=["nested-secret-field", "no-spec", "error-answer", "null-spec"],
)
def test_the_spec_of_the_definition_names_the_values_to_hide_and_without_it_every_value_is_hidden(
    spec: str, reason: str, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    (tmp_path / "config.json").write_text(json.dumps(NESTED_CONFIG))
    (tmp_path / "spec.json").write_text(spec)
    monkeypatch.setattr("sys.stdin", io.StringIO(answer("failed", "token example-access-token of example-org refused")))
    files = ["--config-file", str(tmp_path / "config.json"), "--spec-file", str(tmp_path / "spec.json")]

    assert instance_result.main(["verdict", "--status", "200", *files]) == 0
    assert capsys.readouterr().out == f"failed\t{reason}\n"


@pytest.mark.parametrize(
    ("http_status", "timed_out", "body", "config"),
    [
        (0, True, "", {"mode": "check did not finish"}),
        (200, False, answer("failed"), {"mode": "The check failed."}),
        (500, False, "upstream error", {"mode": "Airbyte answered HTTP"}),
    ],
    ids=["timeout", "failed-silently", "server-error"],
)
def test_a_fixed_reason_is_never_masked(http_status: int, timed_out: bool, body: str, config: dict[str, Any]) -> None:
    assert REDACTED not in verdict(http_status, timed_out, body, config).reason


def test_overlapping_values_are_hidden_as_one() -> None:
    reason = verdict(200, False, answer("failed", "xx abcdef-ghi yy"), {"a": "abcdef", "b": "def-ghi"}).reason

    assert reason == "xx *** yy"


def test_a_config_value_nested_past_the_recursion_limit_leaves_the_verdict_readable() -> None:
    nested = "[" * 100_000

    assert verdict(200, False, answer("failed", "GitHub refused the token"), {"token": nested}) == Verdict(
        False, "GitHub refused the token"
    )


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
