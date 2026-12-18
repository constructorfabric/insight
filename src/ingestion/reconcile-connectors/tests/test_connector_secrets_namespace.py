from __future__ import annotations

import base64
import json
import subprocess
from pathlib import Path

import pytest
from reconcile_inputs import cron_workflow_name
from test_tenants_reconcile_apart import NEIGHBOUR, ROOT, TENANT, TENANT_LABEL, Install

APP_NAMESPACE = "insight"
SECRETS_NAMESPACE = "example-connector-secrets"

KUBECTL = r"""#!/usr/bin/env bash
set -euo pipefail
if [[ "$1" == get && "$2" == namespace ]]; then
  printf 'namespace/%s\n' "$3"
  exit 0
fi
if [[ "$1" == -n && "$3" == get && "$4" == secret ]]; then
  listing="$SECRETS_DIR/$2.json"
  [[ -f "$listing" ]] || { printf 'Error from server (Forbidden): secrets in %s\n' "$2" >&2; exit 1; }
  printf '%s\n' "$*" >> "$SECRET_CALLS"
  [[ "$5" != -l ]] || { cat "$listing"; exit 0; }
  python3 -c '
import json, re, sys
items = [i for i in json.load(open(sys.argv[1]))["items"] if i["metadata"]["name"] == sys.argv[2]]
if not items:
    sys.exit(1)
if not sys.argv[3].startswith("jsonpath={."):
    print(json.dumps(items[0]))
    sys.exit(0)
value = items[0]
for key in re.split(r"(?<!\\)\.", sys.argv[3][len("jsonpath={.") : -1]):
    value = (value or {}).get(key.replace("\\.", "."))
print(value or "", end="")
' "$listing" "$5" "${7:-}"
  exit
fi
exec "$KUBECTL_BASE" "$@"
"""

REAL_CHECK = f"""
eval "$(bash -c 'source "{ROOT}/lib/validate.sh"; declare -f valsec_check_secret')"
"""


def connector_secret(name: str, token: str, tenant: str | None, schedule: str = "") -> dict[str, object]:
    annotations = {"insight.cyberfabric.com/connector": "jira", "insight.cyberfabric.com/source-id": "main"}
    if schedule:
        annotations["insight.cyberfabric.com/schedule"] = schedule
    metadata: dict[str, object] = {"name": name, "annotations": annotations, "resourceVersion": "1"}
    if tenant is not None:
        metadata["labels"] = {TENANT_LABEL: tenant}
    return {"metadata": metadata, "data": {"jira_token": base64.b64encode(token.encode()).decode()}}


class TwoNamespaces(Install):
    def __init__(self, tmp_path: Path) -> None:
        super().__init__(tmp_path)
        kubectl = tmp_path / "bin" / "kubectl"
        base = tmp_path / "kubectl-base"
        kubectl.rename(base)
        kubectl.write_text(KUBECTL, encoding="utf-8")
        kubectl.chmod(0o755)
        (tmp_path / "jira" / "descriptor.yaml").write_text(
            "name: jira\nsecret:\n  required_fields:\n    - jira_token\n", encoding="utf-8"
        )
        self.secrets_dir = tmp_path / "namespaces"
        self.secrets_dir.mkdir()
        self.secret_calls = tmp_path / "secret-calls"
        self.env |= {
            "KUBECTL_BASE": str(base),
            "SECRETS_DIR": str(self.secrets_dir),
            "SECRET_CALLS": str(self.secret_calls),
            "CONNECTOR_SECRETS_NAMESPACE": SECRETS_NAMESPACE,
        }
        self.listing(APP_NAMESPACE)
        self.listing(SECRETS_NAMESPACE)

    def listing(self, namespace: str, *items: dict[str, object]) -> None:
        (self.secrets_dir / f"{namespace}.json").write_text(json.dumps({"items": list(items)}), encoding="utf-8")

    def unreadable(self, namespace: str) -> None:
        (self.secrets_dir / f"{namespace}.json").unlink()

    def tokens(self) -> dict[str, object]:
        return {name: config.get("jira_token") for name, config in self.configs().items()}

    def namespaces_read(self) -> set[str]:
        lines = self.secret_calls.read_text(encoding="utf-8").splitlines() if self.secret_calls.exists() else []
        return {line.split()[1] for line in lines}


@pytest.fixture
def install(tmp_path: Path) -> TwoNamespaces:
    return TwoNamespaces(tmp_path)


def test_a_secret_in_the_connector_secrets_namespace_provisions_its_instance(install: TwoNamespaces) -> None:
    install.listing(SECRETS_NAMESPACE, connector_secret(f"insight-c-{TENANT}-jira-main", "new-token", TENANT))

    result = install.reconcile(stubs=REAL_CHECK)

    assert result.returncode == 0, result.stderr
    assert install.tokens() == {f"jira-main-{TENANT}": "new-token"}
    assert install.schedules() == {cron_workflow_name("jira", TENANT, "main"): TENANT}


def test_the_connector_secrets_namespace_holds_the_instances_of_every_tenant(install: TwoNamespaces) -> None:
    install.listing(
        SECRETS_NAMESPACE,
        connector_secret(f"insight-c-{TENANT}-jira-main", "token-a", TENANT),
        connector_secret(f"insight-c-{NEIGHBOUR}-jira-main", "token-b", NEIGHBOUR),
    )

    result = install.reconcile(stubs=REAL_CHECK)

    assert result.returncode == 0, result.stderr
    assert install.tokens() == {f"jira-main-{TENANT}": "token-a", f"jira-main-{NEIGHBOUR}": "token-b"}


def test_the_new_secret_wins_over_the_legacy_secret_of_the_same_instance(install: TwoNamespaces) -> None:
    install.listing(APP_NAMESPACE, connector_secret("insight-jira-main", "legacy-token", None))
    install.listing(SECRETS_NAMESPACE, connector_secret(f"insight-c-{TENANT}-jira-main", "new-token", TENANT))

    result = install.reconcile(stubs=REAL_CHECK)

    assert result.returncode == 0, result.stderr
    assert install.tokens() == {f"jira-main-{TENANT}": "new-token"}
    assert "insight-jira-main" in result.stderr, "the log must name the ignored legacy Secret"
    assert "claim instance" not in result.stderr, "the two Secrets must not read as a collision"


def test_a_new_secret_of_another_tenant_keeps_the_legacy_instance(install: TwoNamespaces) -> None:
    install.listing(APP_NAMESPACE, connector_secret("insight-jira-main", "legacy-token", None))
    install.listing(SECRETS_NAMESPACE, connector_secret(f"insight-c-{NEIGHBOUR}-jira-main", "new-token", NEIGHBOUR))

    result = install.reconcile(stubs=REAL_CHECK)

    assert result.returncode == 0, result.stderr
    assert install.tokens() == {f"jira-main-{TENANT}": "legacy-token", f"jira-main-{NEIGHBOUR}": "new-token"}


def test_a_legacy_secret_without_a_new_one_keeps_its_instance(install: TwoNamespaces) -> None:
    install.listing(APP_NAMESPACE, connector_secret("insight-jira-main", "legacy-token", None))

    result = install.reconcile(stubs=REAL_CHECK)

    assert result.returncode == 0, result.stderr
    assert install.tokens() == {f"jira-main-{TENANT}": "legacy-token"}


def test_an_unlabelled_secret_in_the_connector_secrets_namespace_gets_no_tenant(install: TwoNamespaces) -> None:
    install.listing(SECRETS_NAMESPACE, connector_secret("insight-c-unlabelled", "new-token", None))
    install.seed(TENANT, "main")

    result = install.reconcile(stubs=REAL_CHECK)

    assert install.sources() == {f"jira-main-{TENANT}": TENANT}, "the instance must stay"
    assert install.tokens() == {f"jira-main-{TENANT}": None}, "the unlabelled Secret must configure nothing"
    assert f"no valid {TENANT_LABEL} label" in result.stderr


@pytest.mark.parametrize("namespace", [APP_NAMESPACE, SECRETS_NAMESPACE])
def test_a_namespace_that_cannot_be_listed_deletes_no_instance(install: TwoNamespaces, namespace: str) -> None:
    install.seed(TENANT, "main")
    install.seed(NEIGHBOUR, "main")
    install.unreadable(namespace)

    result = install.reconcile(stubs=REAL_CHECK)

    assert result.returncode == 2
    assert install.sources() == {f"jira-main-{TENANT}": TENANT, f"jira-main-{NEIGHBOUR}": NEIGHBOUR}
    assert install.schedules() == {
        cron_workflow_name("jira", TENANT, "main"): TENANT,
        cron_workflow_name("jira", NEIGHBOUR, "main"): NEIGHBOUR,
    }


def test_reconcile_refuses_to_start_without_the_namespace_setting(install: TwoNamespaces) -> None:
    del install.env["CONNECTOR_SECRETS_NAMESPACE"]
    install.seed(TENANT, "main")
    install.listing(SECRETS_NAMESPACE, connector_secret(f"insight-c-{TENANT}-jira-main", "new-token", TENANT))

    result = subprocess.run(
        ["bash", str(ROOT / "main.sh"), "reconcile"], env=install.env, capture_output=True, text=True, check=False
    )

    assert result.returncode != 0
    assert "CONNECTOR_SECRETS_NAMESPACE must be set" in result.stderr
    assert install.sources() == {f"jira-main-{TENANT}": TENANT}
    assert install.namespaces_read() == set()


def test_the_schedule_annotation_is_read_from_the_namespace_of_the_secret(install: TwoNamespaces) -> None:
    install.listing(
        SECRETS_NAMESPACE, connector_secret(f"insight-c-{TENANT}-jira-main", "new-token", TENANT, "0 5 * * *")
    )
    script = f"""
    source "{ROOT}/lib/connector-naming.sh"
    disc_secret_borrowers() {{ :; }}
    reconcile_resolve_deployment_schedule jira "$(disc_load_secrets | cut -f3)"
    """

    result = subprocess.run(["bash", "-c", script], env=install.env, capture_output=True, text=True, check=False)

    assert result.returncode == 0, result.stderr
    assert result.stdout == "annotation\n0 5 * * *"
