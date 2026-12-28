"""Two tenants with the same connector and source id reconcile apart.

Drives `reconcile_run` from the connector Secrets to the Airbyte objects and the
CronWorkflows. Airbyte and the cluster are files the fakes read and write, so a
second pass sees what the first one left.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest
import yaml
from reconcile_inputs import PROVISION_ONLY, cron_workflow_name

ROOT = Path(__file__).resolve().parents[1]
VECTORS = json.loads((ROOT / "testdata" / "object-names.json").read_text(encoding="utf-8"))
TENANT = VECTORS[0]["tenant"]
NEIGHBOUR = next(vector["tenant"] for vector in VECTORS if vector["tenant"] != TENANT)
FORMER = "c0000000-0000-4000-8000-000000000003"
TENANT_LABEL = "insight.cyberfabric.com/tenant"

#: Airbyte as a JSON file. `source` and `connection` answer the way
#: `reconcile_sources` and `reconcile_connections` do.
AIRBYTE = r"""
import json, os, sys
path, calls = os.environ["AIRBYTE"], os.environ["CALLS"]
store = json.load(open(path))
command, *args = sys.argv[1:]

def record(line):
    with open(calls, "a") as log:
        log.write(line + "\n")

if command == "list-sources":
    print(json.dumps(store["sources"]))
elif command == "list-connections":
    print(json.dumps(store["connections"]))
elif command == "source":
    name, config, definition = args
    found = [s["sourceId"] for s in store["sources"] if s["name"] == name]
    if found:
        print(f"noop\t{found[0]}")
    else:
        ident = f"src-{len(store['sources']) + 1}"
        store["sources"].append({"name": name, "sourceId": ident, "sourceDefinitionId": definition,
                                 "connectionConfiguration": json.loads(config)})
        record(f"CREATE_SOURCE {name}")
        print(f"create\t{ident}")
elif command == "connection":
    source, name = args
    found = [c["connectionId"] for c in store["connections"] if c["sourceId"] == source]
    if found:
        print(f"noop\t{found[0]}\ttag-1")
    else:
        ident = f"conn-{len(store['connections']) + 1}"
        store["connections"].append({"connectionId": ident, "sourceId": source, "name": name})
        record(f"CREATE_CONNECTION {name}")
        print(f"created\t{ident}")
elif command == "delete-source":
    (ident,) = args
    store["sources"] = [s for s in store["sources"] if s["sourceId"] != ident]
    store["connections"] = [c for c in store["connections"] if c["sourceId"] != ident]
    record(f"DELETE_SOURCE {ident}")
json.dump(store, open(path, "w"))
"""

LIST_CRONWORKFLOWS = r"""
import pathlib, re, sys, yaml
store, selector, template = sys.argv[1:]
wanted = dict(pair.split("=", 1) for pair in selector.split(","))
fields = re.findall(r"\{\.metadata\.(name|labels\.[^}]+)\}", template)
for path in sorted(pathlib.Path(store).iterdir()):
    labels = yaml.safe_load(path.read_text())["metadata"]["labels"]
    if all(labels.get(key) == value for key, value in wanted.items()):
        values = [path.name if field == "name" else labels.get(field[7:].replace("\\.", "."), "") for field in fields]
        print("\t".join(values))
"""

KUBECTL = r"""#!/usr/bin/env bash
set -euo pipefail
store="$CRONWORKFLOWS"
case "$*" in
  *' get secret -l '*) cat "$SECRETS" ;;
  *' get configmap -l '*) cat "$CONFIGMAPS" ;;
  *' get secret '*' -o json') printf '{"metadata": {"resourceVersion": "1"}, "data": {}}' ;;
  'apply -f -')
    manifest="$(cat)"
    name="$(printf '%s' "$manifest" | python3 -c 'import sys, yaml; print(yaml.safe_load(sys.stdin)["metadata"]["name"])')"
    printf '%s' "$manifest" > "$store/$name"
    printf 'cronworkflow.argoproj.io/%s configured\n' "$name" ;;
  *' get cronworkflows.argoproj.io -l '*' -o json') printf '{"items": []}' ;;
  *' get cronworkflows.argoproj.io -l '*' -o jsonpath='*) python3 "$LIST_CRONWORKFLOWS" "$store" "$6" "${8#jsonpath=}" ;;
  *' get cronworkflow.argoproj.io/'*' --ignore-not-found -o json')
    name="${4#cronworkflow.argoproj.io/}"
    [[ ! -f "$store/$name" ]] || python3 -c 'import json, sys, yaml; print(json.dumps(yaml.safe_load(open(sys.argv[1]))))' "$store/$name" ;;
  *' get cronworkflow.argoproj.io/'*' --ignore-not-found -o jsonpath='*)
    name="${4#cronworkflow.argoproj.io/}"
    [[ ! -f "$store/$name" ]] || python3 -c 'import sys, yaml; print(yaml.safe_load(open(sys.argv[1]))["metadata"]["labels"]["insight.cyberfabric.com/tenant"], end="")' "$store/$name" ;;
  *' delete cronworkflow.argoproj.io/'*)
    name="${4#cronworkflow.argoproj.io/}"
    if [[ -f "$store/$name" ]]; then rm "$store/$name"; printf 'deleted %s\n' "$name" >> "$CALLS"; fi ;;
  *) printf 'unexpected kubectl call: %s\n' "$*" >&2; exit 1 ;;
esac
"""

STUBS = (
    r"""
log_init() { :; }
log_close() { :; }
log_run_summary() { :; }
log_line() { printf '%s\n' "$*" >&2; }
ab_destination_credentials_init() { :; }
ab_destination_credentials_close() { :; }
connector_schedules_read() { :; }
connector_schedules_writable() { :; }
disc_load_descriptors() { printf 'jira\t%s\t1\tnocode\t\t\tbronze_jira\n' "$CONNECTOR_DIR"; }
disc_secret_borrowers() { :; }
valsec_check_secret() { :; }
reconcile_definitions() { printf 'noop\tnone\tdef-jira\n'; }
ab_source_definition_spec() { printf '{}'; }
reconcile_instance_settings() { printf '{}'; }
argo_cutover_generation() { :; }
reconcile_catalog_tag() { printf 'tag-1'; }
reconcile_record_catalog() { :; }
argo_resume_cronworkflow() { :; }
reconcile_resolve_deployment_schedule() { printf 'default\n0 1 * * *'; }
reconcile_resolve_schedule() { printf 'default\n0 1 * * *'; }
reconcile_sweep_orphan_schedules() { :; }
argo_warn_foreign_tenant_cronworkflows() { printf 'known tenants %s\n' "$*" >> "$CALLS"; }
sweep_run() { :; }
ab_workspace_id() { printf 'ws-1'; }
ab_list_sources() { python3 "$FAKE_AIRBYTE" list-sources; }
ab_list_connections() { python3 "$FAKE_AIRBYTE" list-connections; }
ab_list_definitions() { printf '[{"name": "jira", "sourceDefinitionId": "def-jira", "custom": true}]'; }
ab_delete_source() { python3 "$FAKE_AIRBYTE" delete-source "$1"; }
reconcile_sources() { python3 "$FAKE_AIRBYTE" source "$5" "$2" "$4"; }
reconcile_connections() { python3 "$FAKE_AIRBYTE" connection "$2" "$5-conn"; }
"""
    + PROVISION_ONLY
    + r"""
removals_record() { printf 'record %s %s %s\n' "$INSIGHT_TENANT_ID" "$1" "$2" >> "$CALLS"; }
"""
)


def secret(name: str, tenant: str | None, source_id: str = "main", connector: str = "jira") -> dict[str, object]:
    metadata: dict[str, object] = {
        "name": name,
        "annotations": {"insight.cyberfabric.com/connector": connector, "insight.cyberfabric.com/source-id": source_id},
    }
    if tenant is not None:
        metadata["labels"] = {TENANT_LABEL: tenant}
    return {"metadata": metadata, "data": {"token": "ZXhhbXBsZQ=="}}


class Install:
    def __init__(self, tmp_path: Path) -> None:
        self.tmp = tmp_path
        self.airbyte = tmp_path / "airbyte.json"
        self.airbyte.write_text(json.dumps({"sources": [], "connections": []}), encoding="utf-8")
        self.cronworkflows = tmp_path / "cronworkflows"
        self.cronworkflows.mkdir()
        self.calls = tmp_path / "calls"
        self.secrets = tmp_path / "secrets.json"
        self.with_secrets(secret("jira-a", TENANT), secret("jira-b", NEIGHBOUR))
        self.configmaps = tmp_path / "configmaps.json"
        self.configmaps.write_text(json.dumps({"items": []}), encoding="utf-8")
        connector = tmp_path / "jira"
        connector.mkdir()
        (connector / "descriptor.yaml").write_text("name: jira\n", encoding="utf-8")
        fake = tmp_path / "fake_airbyte.py"
        fake.write_text(AIRBYTE, encoding="utf-8")
        listing = tmp_path / "list_cronworkflows.py"
        listing.write_text(LIST_CRONWORKFLOWS, encoding="utf-8")
        kubectl = tmp_path / "bin" / "kubectl"
        kubectl.parent.mkdir()
        kubectl.write_text(KUBECTL, encoding="utf-8")
        kubectl.chmod(0o755)
        self.env = {
            **{key: value for key, value in os.environ.items() if not key.startswith("CONNECTOR_SCHEDULES_DB_")},
            "PATH": f"{kubectl.parent}{os.pathsep}{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}",
            "INSIGHT_NAMESPACE": "insight",
            "INSIGHT_TENANT_ID": TENANT,
            "CONNECTORS_DIR": str(tmp_path),
            "AIRBYTE_URL": "http://127.0.0.1:1",
            "ARGO_INSTANCE_ID": "",
            "AIRBYTE": str(self.airbyte),
            "CALLS": str(self.calls),
            "CRONWORKFLOWS": str(self.cronworkflows),
            "SECRETS": str(self.secrets),
            "CONFIGMAPS": str(self.configmaps),
            "CONNECTOR_DIR": str(connector),
            "FAKE_AIRBYTE": str(fake),
            "LIST_CRONWORKFLOWS": str(listing),
        }

    def with_secrets(self, *items: dict[str, object]) -> None:
        self.secrets.write_text(json.dumps({"items": list(items)}), encoding="utf-8")

    def seed(self, tenant: str, source_id: str, connector: str = "jira", *, api: bool = False) -> None:
        store = json.loads(self.airbyte.read_text(encoding="utf-8"))
        ident = f"seed-{connector}-{tenant}-{source_id}"
        store["sources"].append(
            {
                "name": f"{connector}-{source_id}-{tenant}",
                "sourceId": ident,
                "sourceDefinitionId": f"def-{connector}",
                "connectionConfiguration": {"insight_tenant_id": tenant, "insight_source_id": source_id},
            }
        )
        store["connections"].append(
            {"connectionId": f"conn-{ident}", "sourceId": ident, "name": f"{connector}-{source_id}-{tenant}-conn"}
        )
        self.airbyte.write_text(json.dumps(store), encoding="utf-8")
        labels = {
            "app.kubernetes.io/component": "connector-sync",
            TENANT_LABEL: tenant,
            "insight.cyberfabric.com/connector": connector,
            "insight.cyberfabric.com/source-id": source_id,
        }
        if api:
            labels["insight.cyberfabric.com/managed-by"] = "connectors-api"
        manifest = {"kind": "CronWorkflow", "metadata": {"labels": labels}}
        (self.cronworkflows / cron_workflow_name(connector, tenant, source_id)).write_text(
            yaml.safe_dump(manifest), encoding="utf-8"
        )

    def reconcile(self, *arguments: str, stubs: str = "") -> subprocess.CompletedProcess[str]:
        self.calls.unlink(missing_ok=True)
        script = f"""
        set -uo pipefail
        source "{ROOT}/lib/reconcile.sh"
        {STUBS}
        {stubs}
        reconcile_run 0 1 0 {" ".join(f"'{argument}'" for argument in arguments)}
        """
        return subprocess.run(["bash", "-c", script], env=self.env, capture_output=True, text=True, check=False)

    def configs(self) -> dict[str, dict[str, object]]:
        store = json.loads(self.airbyte.read_text(encoding="utf-8"))
        return {s["name"]: s["connectionConfiguration"] for s in store["sources"]}

    def sources(self) -> dict[str, str]:
        store = json.loads(self.airbyte.read_text(encoding="utf-8"))
        return {s["name"]: s["connectionConfiguration"]["insight_tenant_id"] for s in store["sources"]}

    def connections(self) -> dict[str, str]:
        store = json.loads(self.airbyte.read_text(encoding="utf-8"))
        source_names = {s["sourceId"]: s["name"] for s in store["sources"]}
        return {c["name"]: source_names[c["sourceId"]] for c in store["connections"]}

    def schedules(self) -> dict[str, str]:
        return {
            path.name: yaml.safe_load(path.read_text(encoding="utf-8"))["metadata"]["labels"][TENANT_LABEL]
            for path in self.cronworkflows.iterdir()
        }

    def recorded(self) -> list[str]:
        return self.calls.read_text(encoding="utf-8").splitlines() if self.calls.exists() else []


@pytest.fixture
def install(tmp_path: Path) -> Install:
    return Install(tmp_path)


def test_two_tenants_with_one_instance_each_get_their_own_objects_and_keep_them(install: Install) -> None:
    first = install.reconcile()
    after_first = (install.sources(), install.connections(), install.schedules())
    second = install.reconcile()

    assert first.returncode == 0, first.stderr
    assert second.returncode == 0, second.stderr
    assert install.sources() == {f"jira-main-{TENANT}": TENANT, f"jira-main-{NEIGHBOUR}": NEIGHBOUR}
    assert install.connections() == {
        f"jira-main-{TENANT}-conn": f"jira-main-{TENANT}",
        f"jira-main-{NEIGHBOUR}-conn": f"jira-main-{NEIGHBOUR}",
    }
    assert install.schedules() == {
        cron_workflow_name("jira", TENANT, "main"): TENANT,
        cron_workflow_name("jira", NEIGHBOUR, "main"): NEIGHBOUR,
    }
    assert (install.sources(), install.connections(), install.schedules()) == after_first
    assert install.recorded() == [f"known tenants {NEIGHBOUR} {TENANT}"], "the second pass changed an object"


def test_a_tenant_prunes_only_its_own_removed_instance(install: Install) -> None:
    install.seed(NEIGHBOUR, "gone")
    install.seed(FORMER, "main")

    result = install.reconcile()

    assert result.returncode == 0, result.stderr
    assert set(install.sources()) == {f"jira-main-{TENANT}", f"jira-main-{NEIGHBOUR}", f"jira-main-{FORMER}"}
    assert install.schedules() == {
        cron_workflow_name("jira", TENANT, "main"): TENANT,
        cron_workflow_name("jira", NEIGHBOUR, "main"): NEIGHBOUR,
        cron_workflow_name("jira", FORMER, "main"): FORMER,
    }
    assert f"deleted {cron_workflow_name('jira', NEIGHBOUR, 'gone')}" in install.recorded()


def test_one_tenant_that_aborts_does_not_stop_the_other(install: Install) -> None:
    abort = f"""
    eval "$(declare -f _reconcile_one_connector | sed '1s/^_reconcile_one_connector /_next_one_connector /')"
    _reconcile_one_connector() {{ [[ "$INSIGHT_TENANT_ID" != "{NEIGHBOUR}" ]] || exit 1; _next_one_connector "$@"; }}
    """

    result = install.reconcile(stubs=abort)

    assert result.returncode == 2
    assert f"tenant {NEIGHBOUR}: reconcile stopped with exit code 1. The other tenants continue." in result.stderr
    assert install.sources() == {f"jira-main-{TENANT}": TENANT}
    assert install.schedules() == {cron_workflow_name("jira", TENANT, "main"): TENANT}


def test_the_tenant_flag_reconciles_that_tenant_alone(install: Install) -> None:
    result = install.reconcile("", "", NEIGHBOUR)

    assert result.returncode == 0, result.stderr
    assert install.sources() == {f"jira-main-{NEIGHBOUR}": NEIGHBOUR}
    assert install.schedules() == {cron_workflow_name("jira", NEIGHBOUR, "main"): NEIGHBOUR}


def test_a_source_id_without_the_tenant_flag_names_the_instance_of_the_install_tenant(install: Install) -> None:
    result = install.reconcile("jira", "main")

    assert result.returncode == 0, result.stderr
    assert install.sources() == {f"jira-main-{TENANT}": TENANT}


@pytest.mark.parametrize(
    ("api", "narrowed", "kept"),
    [(True, (), False), (True, ("", "", TENANT), True), (False, (), True)],
    ids=["api-instance-full-tick", "api-instance-tenant-flag", "operator-instance-full-tick"],
)
def test_a_full_tick_removes_only_the_api_instances_of_a_tenant_without_a_secret(
    install: Install, api: bool, narrowed: tuple[str, ...], kept: bool
) -> None:
    install.seed(FORMER, "gone", api=api)
    install.seed(FORMER, "main")

    result = install.reconcile(*narrowed)

    assert result.returncode == 0, result.stderr
    assert (f"jira-gone-{FORMER}" in install.sources()) == kept
    assert (cron_workflow_name("jira", FORMER, "gone") in install.schedules()) == kept
    assert f"jira-main-{FORMER}" in install.sources()
    assert cron_workflow_name("jira", FORMER, "main") in install.schedules()


def test_a_mistyped_install_tenant_keeps_the_objects_of_the_former_tenant(install: Install) -> None:
    install.with_secrets(secret("jira-a", None))
    install.seed(FORMER, "main")
    install.env["INSIGHT_TENANT_ID"] = "c0000000-0000-4000-8000-000000000004"

    result = install.reconcile()

    assert result.returncode == 0, result.stderr
    assert f"jira-main-{FORMER}" in install.sources()
    assert cron_workflow_name("jira", FORMER, "main") in install.schedules()


def test_the_tenant_flag_for_a_tenant_without_a_secret_fails_and_changes_nothing(install: Install) -> None:
    result = install.reconcile("", "", FORMER)

    assert result.returncode == 2
    assert f"tenant {FORMER}: no connector Secret names this tenant" in result.stderr
    assert install.sources() == {}
    assert install.schedules() == {}


def test_an_unlabelled_secret_in_the_app_namespace_belongs_to_the_install_tenant(install: Install) -> None:
    install.with_secrets(secret("jira-a", None), secret("jira-b", NEIGHBOUR))

    result = install.reconcile()

    assert result.returncode == 0, result.stderr
    assert install.sources() == {f"jira-main-{TENANT}": TENANT, f"jira-main-{NEIGHBOUR}": NEIGHBOUR}


def test_every_tenant_pass_reads_an_unlabelled_secret_as_the_install_tenant(install: Install) -> None:
    install.with_secrets(secret("jira-a", None), secret("jira-b", NEIGHBOUR, "second"))
    record = r"""
    reconcile_sweep_orphan_schedules() {
      printf 'pass %s reads %s\n' "$INSIGHT_TENANT_ID" "$(disc_load_secrets | cut -f2,5 | tr '\t\n' '= ')" >> "$CALLS"
    }
    """

    result = install.reconcile(stubs=record)

    assert result.returncode == 0, result.stderr
    reads = sorted(line for line in install.recorded() if line.startswith("pass "))
    assert reads == [f"pass {tenant} reads main={TENANT} second={NEIGHBOUR} " for tenant in sorted([TENANT, NEIGHBOUR])]


def test_an_unlabelled_secret_outside_the_app_namespace_is_refused(install: Install) -> None:
    install.with_secrets(secret("jira-a", None))
    script = f'source "{ROOT}/lib/discover.sh"\ndisc_secret_borrowers() {{ :; }}\ndisc_load_secrets example-other'

    result = subprocess.run(["bash", "-c", script], env=install.env, capture_output=True, text=True, check=False)

    assert result.returncode == 0, result.stderr
    assert result.stdout == "jira\tmain\tjira-a\t\t\n", "the row has no tenant"
    assert f"no valid {TENANT_LABEL} label" in result.stderr


RECORD_GC = r"""
reconcile_gc_orphans() { printf 'gc %s\n' "$INSIGHT_TENANT_ID" >> "$CALLS"; }
"""


@pytest.mark.parametrize("left", [True, False], ids=["the-tenant-keeps-a-secret", "the-last-secret-of-the-tenant"])
def test_a_run_for_one_instance_whose_secret_is_gone_removes_that_instance_alone(install: Install, left: bool) -> None:
    tenant = TENANT if left else FORMER
    for each, source_id in ((tenant, "gone"), (tenant, "other"), (NEIGHBOUR, "gone")):
        install.seed(each, source_id)

    result = install.reconcile("jira", "gone", tenant, stubs=RECORD_GC)

    assert result.returncode == 0, result.stderr
    assert install.sources() == {f"jira-other-{tenant}": tenant, f"jira-gone-{NEIGHBOUR}": NEIGHBOUR}
    assert set(install.connections()) == {f"jira-other-{tenant}-conn", f"jira-gone-{NEIGHBOUR}-conn"}
    assert install.schedules() == {
        cron_workflow_name("jira", tenant, "other"): tenant,
        cron_workflow_name("jira", NEIGHBOUR, "gone"): NEIGHBOUR,
    }
    assert not [call for call in install.recorded() if call.startswith("gc ")], "the run pruned more than the instance"


#: jira-directory has no Secret of its own and runs on the Secret of jira (spec 4).
BUNDLED = r"""
disc_load_descriptors() {
  printf 'jira\t%s\t1\tnocode\t\t\tbronze_jira\n' "$CONNECTOR_DIR"
  printf 'jira-directory\t%s\t1\tnocode\t\t\tbronze_jira_directory\n' "$CONNECTOR_DIR"
}
disc_secret_borrowers() { printf 'jira-directory=jira\n'; }
ab_list_definitions() {
  printf '[{"name": "jira", "sourceDefinitionId": "def-jira", "custom": true},
           {"name": "jira-directory", "sourceDefinitionId": "def-jira-directory", "custom": true}]'
}
"""


@pytest.mark.parametrize("left", [True, False], ids=["the-tenant-keeps-a-secret", "the-last-secret-of-the-tenant"])
def test_a_run_for_one_removed_instance_also_removes_its_bundled_instance(install: Install, left: bool) -> None:
    tenant = TENANT if left else FORMER
    for connector in ("jira", "jira-directory"):
        for each, source_id in ((tenant, "gone"), (tenant, "other"), (NEIGHBOUR, "gone")):
            install.seed(each, source_id, connector)

    result = install.reconcile("jira", "gone", tenant, stubs=BUNDLED)

    assert result.returncode == 0, result.stderr
    kept = [(tenant, "other"), (NEIGHBOUR, "gone")]
    connectors = ("jira", "jira-directory")
    assert set(install.sources()) == {f"{c}-{source_id}-{each}" for c in connectors for each, source_id in kept}
    assert set(install.schedules()) == {
        cron_workflow_name(c, each, source_id) for c in connectors for each, source_id in kept
    }
    assert [call for call in install.recorded() if call.startswith("record")] == [
        f"record {tenant} {connector} gone" for connector in connectors
    ]


def test_a_bundled_instance_keeps_its_objects_when_its_own_secret_is_deleted(install: Install) -> None:
    main, own = secret("jira-a", TENANT), secret("jira-own", TENANT, connector="jira-directory")
    for connector in ("jira", "jira-directory"):
        install.seed(TENANT, "main", connector)
    before = (install.sources(), install.connections(), install.schedules())

    for secrets in ((main, own), (main,)):
        install.with_secrets(*secrets)
        result = install.reconcile(stubs=BUNDLED)

        assert result.returncode == 0, result.stderr
        assert (install.sources(), install.connections(), install.schedules()) == before
        assert install.recorded() == [f"known tenants {TENANT}"], "a pass removed or created an object"


@pytest.mark.parametrize(("kept", "gone"), [("1000", "1e3"), ("7", "07")])
def test_a_run_for_one_instance_tells_source_ids_apart_as_text(install: Install, kept: str, gone: str) -> None:
    install.with_secrets(secret("jira-a", TENANT, kept))
    install.seed(TENANT, gone)

    result = install.reconcile("jira", gone, TENANT)

    assert result.returncode == 0, result.stderr
    assert f"jira-{gone}-{TENANT}" not in install.sources()
    assert cron_workflow_name("jira", TENANT, gone) not in install.schedules()


APPEARS_UNDER_THE_LOCK = r"""
reconcile_lock_instance() { [[ ! -f "$SECRETS.next" ]] || mv "$SECRETS.next" "$SECRETS"; }
"""


@pytest.mark.parametrize(
    ("sibling", "arguments"),
    [(True, ()), (False, ()), (True, ("jira", "new", TENANT))],
    ids=["tick-prune", "tick-cascade", "instance-run"],
)
def test_a_removal_reads_the_secrets_again_under_the_lock(
    install: Install, sibling: bool, arguments: tuple[str, ...]
) -> None:
    if not sibling:
        install.with_secrets(secret("jira-b", NEIGHBOUR))
    install.seed(TENANT, "new")
    later = [secret("jira-a", TENANT), secret("jira-b", NEIGHBOUR), secret("jira-new", TENANT, "new")]
    Path(f"{install.secrets}.next").write_text(json.dumps({"items": later}), encoding="utf-8")

    result = install.reconcile(*arguments, stubs=APPEARS_UNDER_THE_LOCK)

    assert result.returncode == 0, result.stderr
    assert f"jira-new-{TENANT}" in install.sources()
    assert cron_workflow_name("jira", TENANT, "new") in install.schedules()


def test_a_failed_source_delete_keeps_the_source_for_the_next_run_and_says_so(install: Install) -> None:
    install.seed(FORMER, "gone")

    failed = install.reconcile("jira", "gone", FORMER, stubs="ab_delete_source() { return 1; }")

    assert failed.returncode == 2
    assert set(install.sources()) == {f"jira-gone-{FORMER}"}
    assert install.schedules() == {}
    assert "The sync CronWorkflow is deleted, and source seed-jira-" in failed.stderr

    rerun = install.reconcile("jira", "gone", FORMER)

    assert rerun.returncode == 0, rerun.stderr
    assert install.sources() == {}


def test_a_failed_schedule_delete_keeps_the_whole_instance(install: Install) -> None:
    install.seed(FORMER, "gone")
    refuse = "argo_delete_instance_cronworkflow() { printf 'the API refused\\n' >&2; return 1; }"

    result = install.reconcile("jira", "gone", FORMER, stubs=refuse)

    assert result.returncode == 2
    assert set(install.sources()) == {f"jira-gone-{FORMER}"}
    assert set(install.schedules()) == {cron_workflow_name("jira", FORMER, "gone")}
    assert "Delete of the sync CronWorkflow failed: the API refused. The instance stays." in result.stderr


@pytest.mark.parametrize(
    ("secrets", "seeded", "arguments"),
    [
        ((secret("jira-a", TENANT), secret("jira-bad", "not-a-uuid", "second")), "second", ()),
        ((secret("jira-bad", "not-a-uuid"), secret("jira-b", NEIGHBOUR)), "main", ()),
        ((secret("jira-a", TENANT), secret("jira-bad", "not-a-uuid", "gone")), "gone", ("jira", "gone", TENANT)),
    ],
    ids=["a-sibling-remains", "no-secret-of-the-tenant-remains", "a-run-for-the-instance"],
)
def test_a_secret_without_a_valid_tenant_keeps_the_instances_of_its_connector(
    install: Install, secrets: tuple[dict[str, object], ...], seeded: str, arguments: tuple[str, ...]
) -> None:
    install.with_secrets(*secrets)
    install.seed(TENANT, seeded)

    result = install.reconcile(*arguments)

    assert result.returncode == 0, result.stderr
    assert f"jira-{seeded}-{TENANT}" in install.sources()
    assert cron_workflow_name("jira", TENANT, seeded) in install.schedules()
    assert "WARN Secret jira-bad has no valid tenant label or source-id annotation." in result.stderr


def test_one_uuid_in_two_spellings_is_one_tenant(install: Install) -> None:
    install.with_secrets(secret("jira-a", TENANT.upper()), secret("jira-b", None, "second"))

    result = install.reconcile()

    assert result.returncode == 0, result.stderr
    assert install.sources() == {f"jira-main-{TENANT}": TENANT, f"jira-second-{TENANT}": TENANT}
    assert install.recorded()[-1] == f"known tenants {TENANT}"


def settings(value: str, tenant: str | None) -> dict[str, object]:
    configmap = secret(f"jira-{value}-settings", tenant)
    configmap["data"] = {"project_selection": value}
    return configmap


@pytest.mark.parametrize(
    ("secrets", "configmaps", "expected"),
    [
        ((secret("jira-a", None), secret("jira-b", NEIGHBOUR)), (settings("legacy", None),), ("legacy", None)),
        (
            (secret("jira-a", TENANT), secret("jira-b", NEIGHBOUR)),
            (settings("ours", TENANT), settings("theirs", NEIGHBOUR)),
            ("ours", "theirs"),
        ),
    ],
    ids=["an-unlabelled-configmap-is-the-install-tenant", "a-labelled-configmap-of-each-tenant"],
)
def test_each_tenant_reads_only_its_own_settings_configmap(
    install: Install,
    secrets: tuple[dict[str, object], ...],
    configmaps: tuple[dict[str, object], ...],
    expected: tuple[str | None, str | None],
) -> None:
    (install.tmp / "jira" / "descriptor.yaml").write_text(
        "name: jira\nsettings:\n  fields:\n    - project_selection\n", encoding="utf-8"
    )
    install.with_secrets(*secrets)
    install.configmaps.write_text(json.dumps({"items": list(configmaps)}), encoding="utf-8")
    real_settings = f"""eval "$(sed -n '/^reconcile_instance_settings() {{/,/^}}/p' "{ROOT}/lib/reconcile.sh")" """

    result = install.reconcile(stubs=real_settings)

    assert result.returncode == 0, result.stderr
    configs = install.configs()
    selected = tuple(configs[f"jira-main-{tenant}"].get("project_selection") for tenant in (TENANT, NEIGHBOUR))
    assert selected == expected, configs


DUPLICATE_OF_NEIGHBOUR = (secret("jira-a", TENANT), secret("jira-b", NEIGHBOUR), secret("jira-b-copy", NEIGHBOUR))
DUPLICATE_OF_TENANT = (secret("jira-legacy", None), secret("jira-a", TENANT), secret("jira-b", NEIGHBOUR))


@pytest.mark.parametrize(
    ("secrets", "held", "claimants", "arguments"),
    [
        (DUPLICATE_OF_NEIGHBOUR, NEIGHBOUR, "jira-b, jira-b-copy", ()),
        (DUPLICATE_OF_TENANT, TENANT, "jira-a, jira-legacy", ()),
        (DUPLICATE_OF_NEIGHBOUR, NEIGHBOUR, "jira-b, jira-b-copy", ("jira", "main", TENANT)),
    ],
    ids=["full-tick", "a-legacy-and-a-labelled-secret", "a-run-for-the-other-tenant"],
)
def test_two_secrets_that_claim_one_instance_hold_their_tenant_alone(
    install: Install, secrets: tuple[dict[str, object], ...], held: str, claimants: str, arguments: tuple[str, ...]
) -> None:
    other = TENANT if held == NEIGHBOUR else NEIGHBOUR
    install.with_secrets(*secrets)
    install.seed(held, "gone")

    result = install.reconcile(*arguments)

    assert set(install.sources()) == {f"jira-gone-{held}", f"jira-main-{other}"}, result.stderr
    error = f"Secrets {claimants} claim instance jira/main of tenant {held}."
    if arguments:
        assert result.returncode == 0, result.stderr
        assert error not in result.stderr
    else:
        assert result.returncode == 2
        assert error in result.stderr


#: jira moves from a manifest definition to a CDK image. Airbyte has one
#: definition for all tenants, and the migration deletes every source bound to it.
MIGRATION = r"""
eval "$(sed -n '/^reconcile_definitions() {/,/^}/p' "$RECONCILE_LIB")"
disc_load_descriptors() { printf 'jira\t%s\t1\tcdk\texample.registry/source-jira:2.0.0\t\tbronze_jira\n' "$CONNECTOR_DIR"; }
ab_list_definitions() { cat "$DEFINITIONS"; }
ab_get_definition() {
  if [[ "$1" == def-jira ]]; then
    printf '{"dockerRepository": "airbyte/source-declarative-manifest", "dockerImageTag": "7.0.0"}'
  else
    printf '{"dockerRepository": "example.registry/source-jira", "dockerImageTag": "2.0.0"}'
  fi
}
ab_get_state() { printf '{}'; }
reconcile_state_is_set() { return 1; }
ab_builder_find_by_definition() { :; }
ab_delete_source_definition() { printf '[]' > "$DEFINITIONS"; printf 'DELETE_DEFINITION %s\n' "$1" >> "$CALLS"; }
ab_create_custom_cdk_definition() {
  printf '[{"name": "jira", "sourceDefinitionId": "def-jira-cdk", "custom": true}]' > "$DEFINITIONS"
  printf 'def-jira-cdk'
}
"""


def definitions_of_sources(install: Install) -> dict[str, str]:
    store = json.loads(install.airbyte.read_text(encoding="utf-8"))
    return {source["name"]: source["sourceDefinitionId"] for source in store["sources"]}


@pytest.fixture
def manifest_install(install: Install) -> Install:
    assert install.reconcile().returncode == 0
    definitions = install.tmp / "definitions.json"
    definitions.write_text(json.dumps([{"name": "jira", "sourceDefinitionId": "def-jira", "custom": True}]))
    install.env |= {"DEFINITIONS": str(definitions), "RECONCILE_LIB": str(ROOT / "lib" / "reconcile.sh")}
    return install


@pytest.mark.parametrize(
    "arguments", [("jira", "main", TENANT), ("", "", NEIGHBOUR)], ids=["one-instance", "one-tenant"]
)
def test_a_narrowed_run_never_migrates_a_definition_that_all_tenants_share(
    manifest_install: Install, arguments: tuple[str, ...]
) -> None:
    before = definitions_of_sources(manifest_install)

    result = manifest_install.reconcile(*arguments, stubs=MIGRATION)

    assert result.returncode == 0, result.stderr
    assert definitions_of_sources(manifest_install) == before
    assert not [call for call in manifest_install.recorded() if call.startswith("DELETE_DEFINITION")]
    assert "The next full tick migrates it. This run skips jira." in result.stderr


def test_a_full_tick_migrates_a_shared_definition_once_and_each_tenant_rebuilds_its_source(
    manifest_install: Install,
) -> None:
    result = manifest_install.reconcile(stubs=MIGRATION)

    assert result.returncode == 0, result.stderr
    assert [call for call in manifest_install.recorded() if call.startswith("DELETE_DEFINITION")] == [
        "DELETE_DEFINITION def-jira"
    ]
    assert definitions_of_sources(manifest_install) == {
        f"jira-main-{TENANT}": "def-jira-cdk",
        f"jira-main-{NEIGHBOUR}": "def-jira-cdk",
    }


def test_a_full_tick_does_not_migrate_while_a_secret_of_the_connector_is_held(manifest_install: Install) -> None:
    manifest_install.with_secrets(
        secret("jira-a", TENANT), secret("jira-b", NEIGHBOUR), secret("jira-bad", "not-a-uuid")
    )
    before = definitions_of_sources(manifest_install)

    result = manifest_install.reconcile(stubs=MIGRATION)

    assert definitions_of_sources(manifest_install) == before, result.stderr
    assert not [call for call in manifest_install.recorded() if call.startswith("DELETE_DEFINITION")]


def test_a_cronworkflow_name_that_two_tenants_render_stays_with_the_tenant_that_has_it(install: Install) -> None:
    colliding = "argo_instance_key() { printf 0000000000; }"

    results = [install.reconcile(stubs=colliding) for _ in range(2)]

    owner = install.schedules().get("jira-0000000000-sync")
    assert [result.returncode for result in results] == [2, 2]
    assert install.schedules() == {"jira-0000000000-sync": owner}
    refusal = f"CronWorkflow jira-0000000000-sync belongs to tenant {owner}."
    assert all(refusal in result.stderr for result in results), results[-1].stderr


def test_a_source_id_annotation_cannot_name_another_tenant(install: Install) -> None:
    install.with_secrets(secret("jira-a", TENANT, f"x\tjira-a\tforged\t{NEIGHBOUR}"))

    result = install.reconcile()

    assert NEIGHBOUR not in install.sources().values(), result.stderr
    assert NEIGHBOUR not in install.schedules().values(), result.stderr
    assert "WARN Secret jira-a has no valid tenant label or source-id annotation." in result.stderr


def test_a_line_about_one_tenant_names_that_tenant_in_its_tenant_id(install: Install) -> None:
    install.with_secrets(
        secret("jira-a", NEIGHBOUR), secret("jira-b", NEIGHBOUR), secret("jira-bad", "not-a-uuid", "second")
    )
    stamped = 'log_line() { printf "tenant_id=%s %s\\n" "${INSIGHT_TENANT_ID:-}" "$*" >&2; }'

    full = install.reconcile(stubs=stamped)
    scoped = install.reconcile("", "", FORMER, stubs=stamped)

    def line(result: subprocess.CompletedProcess[str], text: str) -> str:
        return next(each for each in result.stderr.splitlines() if text in each)

    assert line(full, "claim instance jira/main").startswith(f"tenant_id={NEIGHBOUR} ")
    assert line(full, "Secret jira-bad has no valid").startswith("tenant_id= ")
    assert line(scoped, "no connector Secret names this tenant").startswith(f"tenant_id={FORMER} ")


EVERY_REMOVAL = pytest.mark.parametrize(
    ("secrets", "arguments"),
    [
        ((secret("jira-a", TENANT), secret("jira-b", NEIGHBOUR)), ()),
        ((secret("jira-b", NEIGHBOUR),), ()),
        ((secret("jira-a", TENANT), secret("jira-b", NEIGHBOUR)), ("jira", "gone", TENANT)),
    ],
    ids=["tick-prune", "tick-cascade", "instance-run"],
)


@EVERY_REMOVAL
def test_every_removal_is_recorded_before_the_first_delete(
    install: Install, secrets: tuple[dict[str, object], ...], arguments: tuple[str, ...]
) -> None:
    install.with_secrets(*secrets)
    install.seed(TENANT, "gone")

    result = install.reconcile(*arguments)

    assert result.returncode == 0, result.stderr
    changes = [call for call in install.recorded() if call.startswith(("record", "DELETE", "deleted"))]
    assert changes[0] == f"record {TENANT} jira gone"
    assert sorted(changes[1:]) == [
        f"DELETE_SOURCE seed-jira-{TENANT}-gone",
        f"deleted {cron_workflow_name('jira', TENANT, 'gone')}",
    ]


@EVERY_REMOVAL
def test_a_removal_that_is_not_recorded_deletes_nothing_until_a_later_run_records_it(
    install: Install, secrets: tuple[dict[str, object], ...], arguments: tuple[str, ...]
) -> None:
    install.with_secrets(*secrets)
    install.seed(TENANT, "gone")

    failed = install.reconcile(*arguments, stubs="removals_record() { return 1; }")

    assert failed.returncode == 2
    assert f"jira-gone-{TENANT}" in install.sources()
    assert cron_workflow_name("jira", TENANT, "gone") in install.schedules()

    later = install.reconcile(*arguments)

    assert later.returncode == 0, later.stderr
    assert f"jira-gone-{TENANT}" not in install.sources()
    assert f"record {TENANT} jira gone" in install.recorded()


def test_a_delete_of_an_instance_that_never_ran_records_nothing(install: Install) -> None:
    result = install.reconcile("jira", "never", TENANT)

    assert result.returncode == 0, result.stderr
    assert not [call for call in install.recorded() if call.startswith("record")]


def test_a_source_that_is_already_gone_does_not_keep_its_schedule_out_of_the_record(install: Install) -> None:
    install.seed(TENANT, "gone")
    install.airbyte.write_text(json.dumps({"sources": [], "connections": []}), encoding="utf-8")

    result = install.reconcile("jira", "gone", TENANT)

    assert result.returncode == 0, result.stderr
    assert f"record {TENANT} jira gone" in install.recorded()


def test_the_removals_of_all_tenants_in_one_tick_share_one_rebuild(install: Install) -> None:
    for tenant in (TENANT, NEIGHBOUR):
        install.seed(tenant, "gone")
    rebuild = """
    removals_rebuild() { printf 'rebuild %s\n' "$*" >> "$CALLS"; }
    """

    result = install.reconcile(stubs=rebuild)

    assert result.returncode == 0, result.stderr
    steps = [call for call in install.recorded() if call.startswith(("record", "rebuild"))]
    assert sorted(steps[:-1]) == sorted(f"record {tenant} jira gone" for tenant in (TENANT, NEIGHBOUR))
    assert steps[-1] == "rebuild 1 ERROR jira", "should start after the last removal, with the shipped connectors"


@pytest.mark.parametrize(
    ("arguments", "status", "level"),
    [((), 2, "ERROR"), (("jira", "main", TENANT), 0, "WARN")],
    ids=["tick", "one-instance"],
)
def test_a_rebuild_that_failed_is_a_failure_of_the_tick_and_not_of_a_run_for_one_instance(
    install: Install, arguments: tuple[str, ...], status: int, level: str
) -> None:
    result = install.reconcile(
        *arguments, stubs='removals_rebuild() { printf \'rebuild %s\n\' "$2" >> "$CALLS"; return 1; }'
    )

    assert result.returncode == status, result.stderr
    assert f"rebuild {level}" in install.recorded()
