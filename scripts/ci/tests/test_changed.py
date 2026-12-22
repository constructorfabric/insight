from __future__ import annotations

import fnmatch
import json
import re
import subprocess
import sys
import tomllib
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[3]
SCRIPT = ROOT / "scripts" / "ci" / "changed.py"
BUILD_IMAGES = ROOT / ".github" / "workflows" / "build-images.yml"
HEALTH_SCRIPT = ROOT / "src" / "backend" / "services" / "insight-v3-core" / "tests" / "health.sh"
CI_DIR = ROOT / "scripts" / "ci"
sys.path.insert(0, str(CI_DIR))

import changed  # noqa: E402
from components import COMPONENTS, RECONCILE_GUARD_PATHS  # noqa: E402


def trigger_paths(workflow: str, trigger: str) -> list[str]:
    """The globs under `on.<trigger>.paths` of a workflow. Hand-rolled rather
    than PyYAML: the CI job running this suite installs no dependencies.
    Raises when the block is absent — an empty list would make the caller's
    guard vacuous."""
    globs: list[str] = []
    in_trigger, in_paths = False, False
    for line in workflow.splitlines():
        if re.match(r"^\s{2}\S", line):
            in_trigger, in_paths = line.strip() == f"{trigger}:", False
        elif in_trigger and re.match(r"^\s{4}\S", line):
            in_paths = line.strip() == "paths:"
        elif in_paths:
            item = re.match(r'^\s{6}- "([^"]+)"\s*$', line)
            if item:
                globs.append(item.group(1))
            elif line.strip() and not line.lstrip().startswith("#"):
                in_paths = False
    if not globs:
        raise AssertionError(f"no `on.{trigger}.paths` block found — the trigger-path guard would be vacuous")
    return globs


class ChangedCliTests(unittest.TestCase):
    def test_insight_v3_core_health_allows_a_cold_ci_build(self) -> None:
        self.assertIn("for _ in {1..240}; do", HEALTH_SCRIPT.read_text())

    def test_insight_v3_core_image_is_in_the_delivery_workflow(self) -> None:
        workflow = BUILD_IMAGES.read_text()

        for required in [
            "insight_v3_core: ${{ steps.filter.outputs.insight_v3_core }}",
            "src/backend/services/insight-v3-core/!(helm)/**",
            "backend-insight-v3-core:",
            "merge-insight-v3-core:",
            "${{ env.IMAGE_PREFIX }}/insight-v3-core",
            "INSIGHT_V3_CORE: ${{ needs.changes.outputs.insight_v3_core }}",
            "src/backend/services/insight-v3-core/helm/Chart.yaml",
            "|| needs.changes.outputs.insight_v3_core == 'true'",
        ]:
            self.assertIn(required, workflow)
        self.assertGreaterEqual(workflow.count("- merge-insight-v3-core"), 2)

    def test_compare_ref_selects_the_diff_base(self) -> None:
        result = subprocess.run(
            ["python3", str(SCRIPT), "--compare-ref", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=False
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {"rust": [], "python": [], "js": []})

    def test_insight_v3_core_change_schedules_its_rust_job(self) -> None:
        completed = subprocess.CompletedProcess(
            args=["git", "diff"], returncode=0, stdout="src/backend/services/insight-v3-core/src/gear.rs\n"
        )

        with patch.object(changed.subprocess, "run", return_value=completed):
            matrix = changed.changed_components("origin/main", COMPONENTS)

        jobs = [job for job in matrix["rust"] if job["name"] == "insight-v3-core"]
        self.assertEqual(len(jobs), 1)
        self.assertEqual(
            jobs[0],
            {
                "name": "insight-v3-core",
                "root": "src/backend",
                "package": "insight-v3-core",
                "all_features": True,
                "lint": True,
                "cover": False,
                "test": True,
                "clippy": True,
                "live_db": True,
                "live_ch": True,
                "live_test": "services/insight-v3-core/tests/ci.sh",
                "include_ignored": True,
                "live_db_name": "insight_v3",
                "cover_ignore_regex": "",
            },
        )

    def test_only_insight_v3_core_and_connectors_run_their_ignored_live_suites(self) -> None:
        """identity-resolution's live tests are never #[ignore]d (they skip when
        the URL is unset), so the flag must stay off everywhere else."""
        matrix = changed.all_components(COMPONENTS)

        flagged = {job["name"] for job in matrix["rust"] if job["include_ignored"]}
        self.assertEqual(flagged, {"insight-v3-core", "connectors"})

    def test_only_ingestion_scripts_gets_a_clickhouse_among_python_jobs(self) -> None:
        """The tenant migration's integration suite skips without a ClickHouse,
        so losing the flag would turn it green without running it."""
        matrix = changed.all_components(COMPONENTS)

        flagged = {job["name"] for job in matrix["python"] if job["live_ch"]}
        self.assertEqual(flagged, {"ingestion-scripts"})

    def test_a_python_job_that_starts_clickhouse_takes_a_docker_runner(self) -> None:
        """The small runner has no Docker daemon, so a live_ch job there could
        not start its ClickHouse."""
        matrix = changed.all_components(COMPONENTS)

        on_small = {job["name"] for job in matrix["python"] if job["live_ch"] and job["runner"] == "small"}
        self.assertEqual(on_small, set())

    def test_insight_clickhouse_change_runs_insight_v3_core_tests(self) -> None:
        completed = subprocess.CompletedProcess(
            args=["git", "diff"], returncode=0, stdout="src/backend/libs/insight-clickhouse/src/lib.rs\n"
        )

        with patch.object(changed.subprocess, "run", return_value=completed):
            matrix = changed.changed_components("origin/main", COMPONENTS)

        core_job = next(job for job in matrix["rust"] if job["name"] == "insight-v3-core")
        self.assertTrue(core_job["test"])

    def test_seed_only_diff_schedules_the_seed_component(self) -> None:
        completed = subprocess.CompletedProcess(
            args=["git", "diff"], returncode=0, stdout="src/ingestion/tools/seed/insight_seed/manifest.py\n"
        )

        with patch.object(changed.subprocess, "run", return_value=completed):
            matrix = changed.changed_components("origin/main", COMPONENTS)

        self.assertEqual(matrix["rust"], [])
        self.assertEqual(matrix["js"], [])
        self.assertEqual([job["name"] for job in matrix["python"]], ["insight-seed"])
        job = matrix["python"][0]
        self.assertEqual(job["root"], "src/ingestion/tools/seed")
        self.assertFalse(job["cover"])
        self.assertFalse(job["collect"])

    def test_ci_trigger_paths_cover_every_component_path(self) -> None:
        """A path owned by a registered component must start ci.yml on a push to
        main, or a merge touching only that component never runs its producer job."""
        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text()
        push = trigger_paths(workflow, "push")

        paths = {owned for comp in COMPONENTS for owned in comp["paths"]}
        paths.update(RECONCILE_GUARD_PATHS)
        for owned in sorted(paths):
            probe = owned if "." in owned.rsplit("/", 1)[-1] else owned + "/file"
            self.assertTrue(
                any(fnmatch.fnmatch(probe, g) for g in push), f"ci.yml on.push.paths misses component path: {owned}"
            )

    def test_every_backend_workspace_member_is_a_rust_component(self) -> None:
        """An unregistered crate never gets its own fmt, clippy or test job in CI."""
        with (ROOT / "src" / "backend" / "Cargo.toml").open("rb") as manifest:
            members = tomllib.load(manifest)["workspace"]["members"]

        registered = {path for c in COMPONENTS if c["lang"] == "rust" for path in c["paths"]}
        missing = sorted(m for m in members if f"src/backend/{m}" not in registered)
        self.assertEqual(missing, [], "workspace members without a components.py entry")

    def test_lockfile_change_runs_every_openapi_drift_test(self) -> None:
        completed = subprocess.CompletedProcess(args=["git", "diff"], returncode=0, stdout="src/backend/Cargo.lock\n")

        with patch.object(changed.subprocess, "run", return_value=completed):
            matrix = changed.changed_components("origin/main", COMPONENTS)

        tested = sorted(job["name"] for job in matrix["rust"] if job["test"])
        drift_gated = sorted(c["name"] for c in COMPONENTS if c.get("drift_test"))
        self.assertEqual(tested, drift_gated)
        self.assertFalse(any(job["cover"] for job in matrix["rust"]))

    def test_connectors_changes_run_ignored_clickhouse_tests_without_coverage(self) -> None:
        completed = subprocess.CompletedProcess(
            args=["git", "diff"], returncode=0, stdout="src/backend/services/connectors/src/gear.rs\n"
        )

        with patch.object(changed.subprocess, "run", return_value=completed):
            matrix = changed.changed_components("origin/main", COMPONENTS)

        job = next(job for job in matrix["rust"] if job["name"] == "connectors")
        self.assertIs(job["test"], True)
        self.assertIs(job["cover"], False)
        self.assertIs(job["live_ch"], True)
        self.assertIs(job["include_ignored"], True)

    def test_resource_fixture_change_runs_each_contract_suite(self) -> None:
        fixture = "tests/fixtures/connector-resource-parameters.json"
        completed = subprocess.CompletedProcess(args=["git", "diff"], returncode=0, stdout=f"{fixture}\n")

        with patch.object(changed.subprocess, "run", return_value=completed):
            matrix = changed.changed_components("origin/main", COMPONENTS)

        self.assertIn("connectors", {job["name"] for job in matrix["rust"] if job["test"]})
        self.assertIn(fixture, RECONCILE_GUARD_PATHS)
        ci = (ROOT / ".github" / "workflows" / "ci.yml").read_text()
        self.assertIn(fixture, trigger_paths(ci, "push"))
        self.assertIn("pytest src/ingestion/reconcile-connectors/tests", ci)

        chart_ci = (ROOT / ".github" / "workflows" / "insight-helm.yml").read_text()
        self.assertIn(fixture, trigger_paths(chart_ci, "pull_request"))


if __name__ == "__main__":
    unittest.main()
