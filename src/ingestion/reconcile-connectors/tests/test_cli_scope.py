"""What a tick is asked to touch, and what it refuses to guess.

`--connector` keeps meaning what it always did — one connector, every instance
of it — so existing callers are unaffected by instances existing. `--source-id`
narrows inside that, and only inside it: a source id identifies an instance
within a connector and is not guaranteed unique across the install.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import shutil
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
MAIN = ROOT / "main.sh"

#: What the libraries assert while being sourced. Pointed at nothing reachable
#: on purpose: arguments are settled before the endpoint is probed, so a usage
#: error must not depend on this address answering.
ENV = {
    "PATH": f"{Path(sys.executable).parent}:/usr/bin:/bin",
    "AIRBYTE_URL": "http://127.0.0.1:1",
    "ARGO_SERVICE_ACCOUNT": "insight-reconcile",
    "INSIGHT_NAMESPACE": "insight",
    "CONNECTOR_SECRETS_NAMESPACE": "insight-connector-secrets",
    "CONNECTORS_DIR": str(ROOT.parent / "connectors"),
}


BASH = shutil.which("bash") or "bash"


def run(*args: str, bash: str = BASH) -> subprocess.CompletedProcess[str]:
    return subprocess.run([bash, str(MAIN), *args], capture_output=True, text=True, check=False, env=ENV)


def bash_interpreters() -> list[str]:
    found = {shutil.which("bash"), shutil.which("bash", path="/usr/bin:/bin")}
    return sorted(path for path in found if path)


@pytest.mark.parametrize("bash", bash_interpreters())
def test_main_refuses_a_bash_older_than_4_1_and_runs_under_a_later_one(bash: str) -> None:
    version = subprocess.run(
        [bash, "-c", 'printf "%s %s" "${BASH_VERSINFO[0]}" "${BASH_VERSINFO[1]}"'],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    supported = tuple(map(int, version.split())) >= (4, 1)

    result = run("--help", bash=bash)

    assert (result.returncode, "needs bash 4.1 or later" in result.stderr) == (0 if supported else 2, not supported)


class TestTheScopeFlags:
    def test_a_bare_source_id_is_a_usage_error(self) -> None:
        """Not a global search. Two connectors may both have an instance called
        `main`, so looking for one without naming its connector either picks a
        connector by accident or touches several while claiming to have
        narrowed to one."""
        result = run("reconcile", "--source-id", "claude-team-main")

        assert result.returncode == 64
        assert "--source-id requires --connector" in result.stderr

    def test_a_source_id_with_no_value_is_a_usage_error(self) -> None:
        """A flag whose value is missing is a usage error like any other, and
        answers with usage and 64. Read through a `${2:?}` expansion instead, it
        would end the shell where it stands: no usage, and an exit code this CLI
        does not use for a bad invocation."""
        result = run("reconcile", "--connector", "claude-team", "--source-id")

        assert result.returncode == 64, result.stderr
        assert "--source-id requires ID" in result.stderr
        assert "Usage:" in result.stderr

    def test_a_connector_with_no_value_is_a_usage_error(self) -> None:
        result = run("reconcile", "--connector")

        assert result.returncode == 64, result.stderr
        assert "--connector requires NAME" in result.stderr

    def test_help_answers_without_reaching_the_mover(self) -> None:
        result = run("--help")

        assert result.returncode == 0, result.stderr
        assert "--source-id" in result.stdout
        assert "every instance of it" in result.stdout

    def test_an_unknown_flag_is_a_usage_error_before_anything_is_probed(self) -> None:
        result = run("--not-a-flag")

        assert result.returncode == 64
        assert "unknown arg" in result.stderr
        assert "unreachable" not in result.stderr, "the probe must not have run"

    def test_source_id_with_adopt_is_a_usage_error(self) -> None:
        """Adoption refuses a connector with more than one instance, so there is
        never an instance for this flag to choose between. Accepted and ignored,
        it would read as a narrowing that was applied."""
        result = run("adopt", "--connector", "claude-team", "--source-id", "claude-team-main")

        assert result.returncode == 64
        assert "--source-id applies to reconcile only" in result.stderr

    def test_a_tenant_with_no_value_is_a_usage_error(self) -> None:
        result = run("reconcile", "--tenant")

        assert result.returncode == 64, result.stderr
        assert "--tenant requires ID" in result.stderr

    def test_tenant_with_adopt_is_a_usage_error(self) -> None:
        result = run("adopt", "--tenant", "a0000000-0000-4000-8000-000000000001")

        assert result.returncode == 64
        assert "--tenant applies to reconcile only" in result.stderr

    def test_a_tenant_that_is_not_a_uuid_is_a_usage_error(self) -> None:
        result = run("reconcile", "--tenant", "example-tenant", "--connector", "jira", "--source-id", "main")

        assert result.returncode == 64, result.stderr
        assert "--tenant requires a UUID" in result.stderr

    @pytest.mark.parametrize(
        ("value", "expected"),
        [
            ("A0000000-0000-4000-8000-000000000001", "a0000000-0000-4000-8000-000000000001"),
            ("a00000000000400080000000000000001", None),
            ("example-tenant", None),
            ("00000000-0000-0000-0000-000000000000", None),
        ],
        ids=["uppercase", "too-long", "not-a-uuid", "nil"],
    )
    def test_the_install_tenant_is_read_as_a_canonical_uuid(self, value: str, expected: str | None) -> None:
        script = f'source "{MAIN}"\nresolve_tenant_id'

        result = subprocess.run(
            [BASH, "-c", script], capture_output=True, text=True, check=False, env={**ENV, "INSIGHT_TENANT_ID": value}
        )

        assert (result.returncode, result.stdout) == ((0, expected) if expected else (1, "")), f"should read {value!r}"

    def test_a_tenant_scoped_run_gets_as_far_as_reaching_for_the_mover(self) -> None:
        tenant = "a0000000-0000-4000-8000-000000000001"
        result = run("reconcile", "--tenant", tenant, "--connector", "jira", "--source-id", "main")

        assert result.returncode != 64, result.stderr
        assert "must be set" not in result.stderr, result.stderr

    def test_a_scoped_run_gets_as_far_as_reaching_for_the_mover(self) -> None:
        """The pair is accepted, so the run fails where a run with no mover
        fails — not on its arguments."""
        result = run("reconcile", "--connector", "claude-team", "--source-id", "claude-team-main")

        assert result.returncode != 64, result.stderr
        assert "--source-id requires --connector" not in result.stderr
        assert "must be set" not in result.stderr, result.stderr
