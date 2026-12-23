import shutil
import subprocess
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "tools/migrate-orphan-definition.sh"


def test_migration_without_a_timeout_command_stops_before_any_api_call(tmp_path: Path) -> None:
    bash = shutil.which("bash")
    dirname = shutil.which("dirname")
    assert bash and dirname
    (tmp_path / "dirname").symlink_to(dirname)
    for name in ("kubectl", "curl"):
        command = tmp_path / name
        command.write_text('#!/bin/sh\n: > "$TRACE"\nexit 1\n')
        command.chmod(0o755)

    trace = tmp_path / "api-call"
    result = subprocess.run(
        [bash, str(SCRIPT), "example"],
        env={
            "PATH": str(tmp_path),
            "TRACE": str(trace),
            "INSIGHT_NAMESPACE": "example",
            "INSIGHT_TENANT_ID": "example-tenant",
            "AIRBYTE_URL": "http://127.0.0.1:1",
            "CONNECTORS_DIR": str(tmp_path),
            "RECONCILE_SYNC_PASSWORD_SECRET": "example-sync-password",
        },
        capture_output=True,
        text=True,
        timeout=5,
        check=False,
    )

    assert result.returncode != 0
    assert not trace.exists(), result.stderr
    assert "Migration requires timeout or gtimeout." in result.stderr
    assert "brew install coreutils" in result.stderr
