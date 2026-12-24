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
RUST_IMAGE_FILTERS = ROOT / ".github" / "workflows" / "scripts" / "rust-image-filters.py"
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


def rust_matrix(*paths: str, reverse: dict[str, set[str]] | None = None) -> list[dict]:
    """The rust matrix changed.py emits for a diff of `paths`, over the real Cargo
    graph or over the synthetic `reverse` graph."""
    completed = subprocess.CompletedProcess(args=["git", "diff"], returncode=0, stdout="".join(f"{p}\n" for p in paths))
    graph = changed.backend_reverse_dependencies() if reverse is None else reverse
    with (
        patch.object(changed.subprocess, "run", return_value=completed),
        patch.object(changed, "backend_reverse_dependencies", return_value=graph),
    ):
        return changed.changed_components("origin/main", COMPONENTS)["rust"]


class ChangedCliTests(unittest.TestCase):
    def test_insight_v3_core_health_allows_a_cold_ci_build(self) -> None:
        self.assertIn("for _ in {1..240}; do", HEALTH_SCRIPT.read_text())

    def test_insight_v3_core_ships_in_the_analytics_image_only(self) -> None:
        workflow = BUILD_IMAGES.read_text()

        self.assertNotIn("insight-v3-core", workflow)
        filters = subprocess.run(
            ["python3", str(RUST_IMAGE_FILTERS)], cwd=ROOT, capture_output=True, text=True, check=True
        ).stdout
        self.assertNotIn("insight_v3_core:", filters)
        analytics = filters.split("analytics:\n", 1)[1].split("\nauthenticator:", 1)[0]
        self.assertIn("  - 'src/backend/services/insight-v3-core/!(helm)/**'", analytics)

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
                "live_db_extra": "analytics",
                "migrate": "services/insight-v3-core/tests/migrate.sh",
                "cover_ignore_regex": "",
            },
        )

    def test_only_analytics_insight_v3_core_and_connectors_run_their_ignored_live_suites(self) -> None:
        """The plain test step passes `--include-ignored` only for these crates."""
        matrix = changed.all_components(COMPONENTS)

        flagged = {job["name"] for job in matrix["rust"] if job["include_ignored"]}
        self.assertEqual(flagged, {"analytics", "insight-v3-core", "connectors"})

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

    def test_a_change_to_the_analytics_host_runs_insight_v3_core_tests(self) -> None:
        completed = subprocess.CompletedProcess(
            args=["git", "diff"], returncode=0, stdout="src/backend/services/analytics/src/main.rs\n"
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
        paths.update(changed.CI_FILE_PROBES)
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

    def test_workspace_file_change_tests_every_backend_crate_without_coverage(self) -> None:
        backend = sorted(c["name"] for c in COMPONENTS if c["lang"] == "rust" and c["root"] == "src/backend")
        for path in ("src/backend/Cargo.lock", "src/backend/Cargo.toml", "src/backend/clippy.toml"):
            matrix = rust_matrix(path)

            tested = sorted(job["name"] for job in matrix if job["test"])
            self.assertEqual(tested, backend, f"should test every backend crate: {path}")
            self.assertFalse(any(job["cover"] for job in matrix), f"should not collect coverage: {path}")

    def test_lib_change_tests_only_its_dependents_and_covers_only_the_lib(self) -> None:
        reverse = {"insight-http-client": {"authenticator-sdk"}, "authenticator-sdk": {"analytics"}}

        matrix = rust_matrix("src/backend/libs/insight-http-client/src/lib.rs", reverse=reverse)

        tested = sorted(job["name"] for job in matrix if job["test"])
        covered = [job["name"] for job in matrix if job["cover"]]
        self.assertEqual(tested, ["analytics", "authenticator-sdk", "insight-http-client"])
        self.assertEqual(covered, ["insight-http-client"])

    def test_service_change_without_dependents_runs_only_that_service(self) -> None:
        matrix = rust_matrix("src/backend/services/git-cli-proxy/src/main.rs", reverse={})

        self.assertEqual([(job["name"], job["test"], job["cover"]) for job in matrix], [("git-cli-proxy", True, True)])

    def test_service_change_tests_the_services_that_link_it(self) -> None:
        matrix = rust_matrix("src/backend/services/insight-v3-core/src/gear.rs")

        analytics = next(job for job in matrix if job["name"] == "analytics")
        self.assertEqual((analytics["test"], analytics["cover"]), (True, False))
        self.assertTrue(analytics["include_ignored"], "a dependent run must still run the live suites")

    def test_a_crate_file_outside_the_workspace_does_not_test_dependents(self) -> None:
        matrix = rust_matrix(
            "src/frontend/src/lib/custom/range-grains.json", reverse={"insight-v3-core": {"analytics"}}
        )

        self.assertEqual([job["name"] for job in matrix], ["insight-v3-core"])

    def test_dependents_are_found_through_intermediate_crates(self) -> None:
        reverse = {"base": {"middle"}, "middle": {"top"}, "top": set()}

        self.assertEqual(changed.transitive_dependents(["base"], reverse), {"middle", "top"})

    def test_every_dependency_table_and_renamed_dependency_counts(self) -> None:
        workspace_dependencies = {"renamed": {"package": "real-name", "path": "libs/real-name"}}
        manifest = {
            "dependencies": {"plain": "1", "renamed": {"workspace": True}},
            "dev-dependencies": {"dev-only": {"workspace": True}},
            "build-dependencies": {"build-only": "1"},
            "target": {"cfg(unix)": {"dependencies": {"unix-only": "1"}}},
        }

        self.assertEqual(
            changed._manifest_dependencies(manifest, workspace_dependencies),
            {"plain", "real-name", "dev-only", "build-only", "unix-only"},
        )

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

    def _matrix_for(self, diff: str) -> dict[str, list]:
        completed = subprocess.CompletedProcess(args=["git", "diff"], returncode=0, stdout=diff)
        with patch.object(changed.subprocess, "run", return_value=completed):
            return changed.changed_components("origin/main", COMPONENTS)

    def test_ci_cache_action_change_runs_a_rust_job(self) -> None:
        """No component owns the composite action, so without a probe a break
        in it shows up later, on an unrelated pull request."""
        matrix = self._matrix_for(".github/actions/ci-cache/setup.sh\n.github/actions/ci-cache/stats/post.js\n")

        self.assertEqual(matrix["python"], [])
        self.assertEqual(matrix["js"], [])
        self.assertEqual(len(matrix["rust"]), 1)
        job = matrix["rust"][0]
        self.assertEqual(job["name"], "insight-print-config")
        self.assertTrue(job["lint"] and job["test"] and job["cover"])

    def test_ci_script_change_runs_one_covered_job_per_language(self) -> None:
        matrix = self._matrix_for("scripts/ci/coverage.py\n")

        for lang in ("rust", "python", "js"):
            self.assertEqual(len(matrix[lang]), 1, lang)
            self.assertTrue(matrix[lang][0]["cover"], lang)

    def test_ci_workflow_change_enters_every_conditional_producer_step(self) -> None:
        """Each `if:` of the producer jobs must run on a ci.yml change, or a
        break in that step passes here and fails the next unrelated PR."""
        matrix = self._matrix_for(".github/workflows/ci.yml\n")

        rust, python = matrix["rust"], matrix["python"]
        steps = {
            "rust live_db": any(j["live_db"] for j in rust),
            "rust live_ch": any(j["live_ch"] for j in rust),
            "rust coverage with a database": any(j["cover"] and j["live_db"] for j in rust),
            "rust test without coverage": any(j["test"] and not j["cover"] for j in rust),
            "rust live_test": any(j["live_test"] for j in rust),
            "rust include_ignored": any(j["include_ignored"] for j in rust),
            "python live_ch": any(j["live_ch"] for j in python),
            "python coverage": any(j["cover"] and j["collect"] for j in python),
            "js coverage": any(j["cover"] for j in matrix["js"]),
        }
        self.assertEqual([step for step, hit in steps.items() if not hit], [])

    def test_registry_entry_change_runs_that_component(self) -> None:
        diff = subprocess.CompletedProcess(args=["git", "diff"], returncode=0, stdout="scripts/ci/components.py\n")
        with (
            patch.object(changed.subprocess, "run", return_value=diff),
            patch.object(changed, "registry_changes", return_value={"connectors", "routegen"}) as registry,
        ):
            matrix = changed.changed_components("origin/main", COMPONENTS)

        registry.assert_called_once_with("origin/main", COMPONENTS)
        names = {job["name"] for lang in matrix.values() for job in lang}
        self.assertTrue({"connectors", "routegen", *changed.CI_FILE_PROBES["scripts/ci"]} <= names)
        self.assertNotIn("identity-resolution", names)

    def test_registry_changes_compares_entries_with_the_merge_base(self) -> None:
        base = [dict(c) for c in COMPONENTS if c["name"] != "routegen"]  # routegen is new at HEAD
        next(c for c in base if c["name"] == "connectors")["live_db_name"] = "something-else"
        source = "COMPONENTS = " + repr(base) + "\n"

        def run(cmd, **_kwargs):
            out = "abc123\n" if cmd[1] == "merge-base" else source
            return subprocess.CompletedProcess(args=cmd, returncode=0, stdout=out)

        with patch.object(changed.subprocess, "run", side_effect=run):
            self.assertEqual(changed.registry_changes("origin/main", COMPONENTS), {"connectors", "routegen"})

    def test_registry_changes_at_head_is_empty(self) -> None:
        self.assertEqual(changed.registry_changes("HEAD", COMPONENTS), set())

    def test_start_clickhouse_change_runs_a_live_clickhouse_job_per_language(self) -> None:
        matrix = self._matrix_for(".github/workflows/scripts/start-clickhouse.sh\n")

        self.assertEqual([job["name"] for job in matrix["rust"]], ["insight-clickhouse"])
        self.assertEqual([job["name"] for job in matrix["python"]], ["ingestion-scripts"])
        self.assertEqual(matrix["js"], [])
        self.assertTrue(matrix["rust"][0]["live_ch"] and matrix["rust"][0]["cover"])
        self.assertTrue(matrix["python"][0]["live_ch"])

    def test_schedule_refusals_change_runs_the_service_and_portal_tests(self) -> None:
        matrix = self._matrix_for("tests/fixtures/connector-schedule-refusals.json\n")

        self.assertEqual([job["name"] for job in matrix["rust"]], ["connectors"])
        self.assertTrue(matrix["rust"][0]["test"])
        self.assertEqual([job["name"] for job in matrix["js"]], ["frontend"])
        self.assertEqual(matrix["python"], [])

    def test_other_workflow_or_action_change_runs_no_job(self) -> None:
        matrix = self._matrix_for(".github/workflows/security.yml\n.github/actions/install-scanners/action.yml\n")

        self.assertEqual(matrix, {"rust": [], "python": [], "js": []})

    def test_every_ci_file_probe_is_a_registered_component(self) -> None:
        """A renamed component would otherwise drop out of the probe silently."""
        names = {comp["name"] for comp in COMPONENTS}
        for path, probes in changed.CI_FILE_PROBES.items():
            for probe in probes:
                self.assertIn(probe, names, path)


if __name__ == "__main__":
    unittest.main()
