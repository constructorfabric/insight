"""The sync CronWorkflow name of an instance, and the rename to it.

`testdata/object-names.json` holds the vectors that reconcile and the
connectors service both read. A change to one copy of the rule fails here or in
the Rust test `workflow_names_match_the_vectors_reconcile_shares`.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

import connector_suspension as suspension
import pytest
import yaml
from reconcile_inputs import cron_workflow_name

ROOT = Path(__file__).resolve().parents[1]
ARGO = ROOT / "lib" / "argo.sh"
VECTORS = json.loads((ROOT / "testdata" / "object-names.json").read_text(encoding="utf-8"))
TENANT = VECTORS[0]["tenant"]
#: `kubectl patch --type merge` on a stored CronWorkflow. The patches here set values and remove none.
MERGE_PATCH = """import json, sys, yaml

def merge(target, patch):
    return target | {key: merge(target.get(key, {}), value) if isinstance(value, dict) else value
                     for key, value in patch.items()}

path, patch = sys.argv[1], json.loads(sys.argv[2])
with open(path) as stored:
    job = yaml.safe_load(stored)
with open(path, "w") as stored:
    yaml.safe_dump(merge(job, patch), stored)
"""
NEIGHBOUR = next(vector["tenant"] for vector in VECTORS if vector["tenant"] != TENANT)


def _bash(script: str, *args: str, **env: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["bash", "-c", f'source "{ARGO}"\n{script}', "argo-test", *args],
        env={
            **{key: value for key, value in os.environ.items() if not key.startswith("CONNECTOR_SCHEDULES_DB_")},
            "INSIGHT_NAMESPACE": "example",
            "ARGO_SERVICE_ACCOUNT": "example-reconcile",
            "ARGO_INSTANCE_ID": "",
            "PATH": f"{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}",
            **env,
        },
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.parametrize("vector", VECTORS, ids=[vector["case"] for vector in VECTORS])
def test_reconcile_names_each_instance_as_the_shared_vectors_say(vector: dict[str, str | None]) -> None:
    result = _bash('argo_cron_workflow_name "$@"', vector["connector"], vector["tenant"], vector["source_id"])

    if vector["cron_workflow"] is None:
        assert result.returncode == 1, result.stdout
        assert "Argo accepts at most 52" in result.stderr
    else:
        assert result.returncode == 0, result.stderr
        assert result.stdout == vector["cron_workflow"]
        assert cron_workflow_name(vector["connector"], vector["tenant"], vector["source_id"]) == result.stdout


def test_the_vectors_that_collided_under_the_tenant_prefix_rule_give_distinct_names() -> None:
    names = [vector["cron_workflow"] for vector in VECTORS if vector["cron_workflow"] is not None]

    assert len(set(names)) == len(names), names


def test_two_instances_that_render_one_name_are_refused() -> None:
    result = _bash(
        'argo_instance_key() { printf 0000000000; }\nargo_assert_distinct_cron_names "$@"',
        "jira",
        TENANT,
        "main",
        "second",
    )

    assert result.returncode == 1
    assert "both name their CronWorkflow jira-0000000000-sync" in result.stderr


def test_main_and_a_source_id_that_repeats_the_connector_pass_the_guard() -> None:
    result = _bash('argo_assert_distinct_cron_names "$@"', "jira", TENANT, "main", "jira-main")

    assert result.returncode == 0, result.stderr


class TestRename:
    @pytest.fixture(autouse=True)
    def _cluster(self, tmp_path: Path) -> None:
        self.store = tmp_path / "cronworkflows"
        self.store.mkdir()
        self.workflows = tmp_path / "workflows"
        self.workflows.mkdir()
        merge_patch = tmp_path / "merge_patch.py"
        merge_patch.write_text(MERGE_PATCH, encoding="utf-8")
        kubectl = tmp_path / "bin" / "kubectl"
        kubectl.parent.mkdir()
        kubectl.write_text(
            f"""#!/usr/bin/env bash
set -euo pipefail
store={self.store}
workflows={self.workflows}
case "$*" in
  'apply -f -'|'create -f -')
    manifest="$(cat)"
    name="$(printf '%s' "$manifest" | python3 -c 'import sys, yaml; print(yaml.safe_load(sys.stdin)["metadata"]["name"])')"
    [[ "$1" == apply || ! -f "$store/$name" ]] || {{ printf 'AlreadyExists\\n' >&2; exit 1; }}
    printf '%s' "$manifest" > "$store/$name"
    printf 'cronworkflow.argoproj.io/%s %s\\n' "$name" "$1" ;;
  *' get cronworkflows.argoproj.io -l '*' -o json')
    python3 -c 'import json, os, sys, yaml; print(json.dumps({{"items": [yaml.safe_load(open(os.path.join(sys.argv[1], n))) for n in sorted(os.listdir(sys.argv[1]))]}}))' "$store" ;;
  *' get cronworkflow.argoproj.io/'*' --ignore-not-found -o jsonpath='*)
    name="${{4#cronworkflow.argoproj.io/}}"
    [[ ! -f "$store/$name" ]] || python3 -c 'import sys, yaml; print(yaml.safe_load(open(sys.argv[1]))["metadata"]["labels"]["insight.cyberfabric.com/tenant"], end="")' "$store/$name" ;;
  *' patch cronworkflow.argoproj.io/'*' --type merge -p '*)
    python3 {merge_patch} "$store/${{4#cronworkflow.argoproj.io/}}" "$8" ;;
  *' get workflows.argoproj.io -l workflows.argoproj.io/cron-workflow='*',workflows.argoproj.io/completed!=true -o name')
    selected="${{6#workflows.argoproj.io/cron-workflow=}}"
    for workflow in "$workflows"/*; do
      [[ -f "$workflow" ]] || continue
      read -r owner completed < "$workflow"
      [[ "$owner" != "${{selected%%,*}}" || "$completed" == true ]] || printf 'workflow.argoproj.io/%s\\n' "${{workflow##*/}}"
    done ;;
  *' delete cronworkflow.argoproj.io/'*' --ignore-not-found')
    name="${{4#cronworkflow.argoproj.io/}}"
    [[ -f "$store/$name" ]] || exit 0
    rm "$store/$name"
    printf 'cronworkflow.argoproj.io "%s" deleted\\n' "$name"
    # The garbage collector: the default cascade deletes the Workflows that the CronWorkflow owns.
    for workflow in "$workflows"/*; do
      [[ -f "$workflow" ]] || continue
      read -r owner _ < "$workflow"
      [[ "$owner" != "$name" ]] || rm "$workflow"
    done ;;
  *) printf 'unexpected kubectl call: %s\\n' "$*" >&2; exit 1 ;;
esac
""",
            encoding="utf-8",
        )
        kubectl.chmod(0o755)
        self.path = f"{kubectl.parent}{os.pathsep}{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}"

    def _seed(self, *names: str, tenant: str = TENANT) -> None:
        for name in names:
            manifest = {"kind": "CronWorkflow", "metadata": {"labels": {"insight.cyberfabric.com/tenant": tenant}}}
            (self.store / name).write_text(yaml.safe_dump(manifest), encoding="utf-8")

    def _seed_workflow(self, name: str, cron_workflow: str, *, completed: bool) -> None:
        (self.workflows / name).write_text(f"{cron_workflow} {str(completed).lower()}\n")

    def _finish(self, name: str) -> None:
        owner, _ = (self.workflows / name).read_text().split()
        (self.workflows / name).write_text(f"{owner} true\n")

    def _cronworkflows(self) -> dict[str, dict]:
        return {path.name: yaml.safe_load(path.read_text()) for path in self.store.iterdir()}

    def _schedules(self) -> list[str]:
        return sorted(name for name, job in self._cronworkflows().items() if not job.get("spec", {}).get("suspend"))

    def _apply(self, source_id: str) -> subprocess.CompletedProcess[str]:
        return _bash(
            'argo_apply_cronworkflow "$@"',
            "jira",
            f"jira-{source_id}-{TENANT}-conn",
            "0 4 * * *",
            TENANT,
            source_id,
            "",
            "descriptor",
            PATH=self.path,
        )

    def test_an_instance_ends_with_exactly_one_sync_cronworkflow_named_by_its_key(self) -> None:
        self._seed("jira-main-0f6b3c2e-sync", f"jira-{TENANT}-sync", "jira-0f6b3c2e-sync")

        for _ in range(2):
            result = self._apply("main")
            assert result.returncode == 0, result.stderr

        assert sorted(path.name for path in self.store.iterdir()) == ["jira-9df6d4da4e9c9141d4f6-sync"]
        labels = yaml.safe_load((self.store / "jira-9df6d4da4e9c9141d4f6-sync").read_text())["metadata"]["labels"]
        assert {key: labels[key] for key in labels if key.startswith("insight.cyberfabric.com/")} == {
            "insight.cyberfabric.com/tenant": TENANT,
            "insight.cyberfabric.com/connector": "jira",
            "insight.cyberfabric.com/source-id": "main",
        }

    def test_a_sync_that_runs_during_the_rename_finishes_and_only_one_schedule_starts_syncs(self) -> None:
        self._seed("jira-main-0f6b3c2e-sync")
        self._seed_workflow("running", "jira-main-0f6b3c2e-sync", completed=False)
        self._seed_workflow("finished", "jira-main-0f6b3c2e-sync", completed=True)
        self._seed_workflow("of-a-sibling", "jira-second-0f6b3c2e-sync", completed=True)

        result = self._apply("main")

        assert result.returncode == 0, result.stderr
        assert self._schedules() == ["jira-9df6d4da4e9c9141d4f6-sync"]
        assert sorted(self._cronworkflows()) == ["jira-9df6d4da4e9c9141d4f6-sync", "jira-main-0f6b3c2e-sync"]
        retired = self._cronworkflows()["jira-main-0f6b3c2e-sync"]
        assert retired["metadata"]["annotations"] == {suspension.RETIRED: "true"}
        assert sorted(path.name for path in self.workflows.iterdir()) == ["finished", "of-a-sibling", "running"]

    def test_the_earlier_cronworkflow_and_its_workflows_go_on_the_apply_after_its_last_sync(self) -> None:
        """A Workflow of a scheduled sync has no TTL. Its CronWorkflow is the
        owner that limits its history, so it must not outlive that owner."""
        self._seed("jira-main-0f6b3c2e-sync")
        self._seed_workflow("running", "jira-main-0f6b3c2e-sync", completed=False)
        self._seed_workflow("finished", "jira-main-0f6b3c2e-sync", completed=True)
        self._seed_workflow("of-a-sibling", "jira-second-0f6b3c2e-sync", completed=False)
        assert self._apply("main").returncode == 0
        self._finish("running")

        result = self._apply("main")

        assert result.returncode == 0, result.stderr
        assert sorted(self._cronworkflows()) == ["jira-9df6d4da4e9c9141d4f6-sync"]
        assert sorted(path.name for path in self.workflows.iterdir()) == ["of-a-sibling"]

    def test_the_rename_of_one_instance_leaves_its_sibling_alone(self) -> None:
        sibling = cron_workflow_name("jira", TENANT, "second")
        self._seed("jira-main-0f6b3c2e-sync", "jira-second-0f6b3c2e-sync", sibling)

        result = self._apply("main")

        assert result.returncode == 0, result.stderr
        assert sorted(path.name for path in self.store.iterdir()) == sorted(
            ["jira-9df6d4da4e9c9141d4f6-sync", "jira-second-0f6b3c2e-sync", sibling]
        )

    def test_an_earlier_name_of_another_tenant_is_left_alone(self) -> None:
        assert NEIGHBOUR[:8] == TENANT[:8], "the two tenants must have the same earlier names"
        self._seed("jira-main-0f6b3c2e-sync", "jira-0f6b3c2e-sync", tenant=NEIGHBOUR)

        result = self._apply("main")

        assert result.returncode == 0, result.stderr
        assert sorted(path.name for path in self.store.iterdir()) == sorted(
            ["jira-9df6d4da4e9c9141d4f6-sync", "jira-main-0f6b3c2e-sync", "jira-0f6b3c2e-sync"]
        )

    @pytest.mark.parametrize(
        ("annotations", "source_id", "carried"),
        [({}, "main", True), ({suspension.RETIRED: "true"}, "main", False), ({}, "second", False)],
        ids=["operator-pause", "retired", "of-a-sibling"],
    )
    def test_the_rename_keeps_an_operator_pause_without_the_schedules_database(
        self, annotations: dict[str, str], source_id: str, carried: bool
    ) -> None:
        earlier = {
            "kind": "CronWorkflow",
            "metadata": {
                "name": "jira-main-0f6b3c2e-sync",
                "labels": {
                    "app.kubernetes.io/component": "connector-sync",
                    "insight.cyberfabric.com/tenant": TENANT,
                    "insight.cyberfabric.com/connector": "jira",
                },
                "annotations": annotations,
            },
            "spec": {
                "suspend": True,
                "workflowSpec": {"arguments": {"parameters": [{"name": "insight_source_id", "value": source_id}]}},
            },
        }
        (self.store / "jira-main-0f6b3c2e-sync").write_text(yaml.safe_dump(earlier), encoding="utf-8")

        result = self._apply("main")

        assert result.returncode == 0, result.stderr
        assert self._schedules() == ([] if carried else ["jira-9df6d4da4e9c9141d4f6-sync"])

    def test_removing_an_instance_deletes_its_current_and_its_former_name(self) -> None:
        sibling = cron_workflow_name("jira", TENANT, "second")
        self._seed("jira-main-0f6b3c2e-sync", "jira-9df6d4da4e9c9141d4f6-sync", sibling)

        result = _bash('argo_delete_instance_cronworkflow "$@"', "jira", TENANT, "main", PATH=self.path)

        assert result.returncode == 0, result.stderr
        assert sorted(path.name for path in self.store.iterdir()) == [sibling]
