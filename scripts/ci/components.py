#!/usr/bin/env python3
"""Insight coverage component registry — the single source of truth shared by
`coverage.py` (processes reports → per-component gate) and `changed.py` (emits
the CI matrix). Pure data + lookup: no CLI, no side effects, never runs tests.

Per component: name, lang, root (collection cwd), paths (repo-relative prefixes
for bucketing), plus per-language extras consumed by the CI producer jobs:
  rust   -> package (cargo package name); all_features (default True);
            include_ignored (the crate keeps its live-database suites
            `#[ignore]`d so a plain local `cargo test` stays offline; the CI
            test step passes `--include-ignored` once the containers are up)
  python -> cov_package (the source_* package to measure); collect (False ⇒
            plain pytest, no Cobertura produced or uploaded)
  js     -> none (the package.json scripts under `root` carry the collection)

Nocode (declarative-YAML) connectors are excluded — no first-party code to
line-cover.
"""

from __future__ import annotations

from pathlib import Path

ROOT = Path(__file__).parent.parent.parent.absolute()

# Base branch for the diff-cover patch gate and the changed-component matrix.
COMPARE_BRANCH = "origin/main"

CONNECTOR_RESOURCE_FIXTURE = "tests/fixtures/connector-resource-parameters.json"
RECONCILE_GUARD_PATHS = ("src/ingestion/reconcile-connectors", CONNECTOR_RESOURCE_FIXTURE)

COMPONENTS = [
    # Rust: `cargo llvm-cov --package <package>` run in <root>. Each --package
    # report includes cross-crate files and the gate merges all reports (max
    # hits/line), so a lib's coverage reflects tests in other crates too, not
    # just its own.
    {
        "name": "insight-clickhouse",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-clickhouse",
        # live_ch: the two-tenant scope test reads a real ClickHouse
        # (INTEGRATION_TESTS_CLICKHOUSE_URL) and skips without one.
        "live_ch": True,
        "paths": ["src/backend/libs/insight-clickhouse"],
    },
    # cover=False (mirrors identity-resolution): the crate is an I/O shell over
    # a `MariaDB` session — connect, `GET_LOCK`, the ledger read, the schema
    # probes — exercised by the env-gated live tests in the two services that
    # depend on it, which skip cleanly in CI, so only a handful of pure-logic
    # lines would count and the crate would gate far below the 80% line. fmt +
    # clippy + tests still run and gate the pipeline. Re-enable coverage when
    # the crate carries its own MariaDB-backed suite.
    {
        "name": "insight-migration",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-migration",
        "cover": False,
        "paths": ["src/backend/libs/insight-migration"],
    },
    # cover=False: the Kafka send path needs a live Redpanda, which CI does not
    # start. The envelope and the producer queue have unit tests; the Redpanda
    # test is #[ignore]d (INTEGRATION_TESTS_REDPANDA_BROKERS).
    {
        "name": "insight-audit",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-audit",
        "cover": False,
        "paths": ["src/backend/libs/insight-audit"],
    },
    {
        "name": "insight-external-sources",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-external-sources",
        "paths": ["src/backend/libs/insight-external-sources"],
    },
    {
        "name": "insight-http-client",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-http-client",
        "paths": ["src/backend/libs/insight-http-client"],
    },
    {
        "name": "insight-http-metrics",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-http-metrics",
        "paths": ["src/backend/libs/insight-http-metrics"],
    },
    {
        "name": "insight-http-retry-after",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-http-retry-after",
        "paths": ["src/backend/libs/insight-http-retry-after"],
    },
    {
        "name": "insight-log-context",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-log-context",
        "paths": ["src/backend/libs/insight-log-context"],
    },
    {
        "name": "insight-identity",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-identity",
        "cover_ignore_regex": "src/backend/libs/(authenticator-sdk|insight-http-client)/",
        "paths": ["src/backend/libs/insight-identity"],
    },
    {
        "name": "insight-mcp",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-mcp",
        "cover_ignore_regex": "src/backend/libs/insight-http-client/",
        "paths": ["src/backend/libs/insight-mcp"],
    },
    {
        "name": "insight-openapi",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-openapi",
        "paths": ["src/backend/libs/insight-openapi"],
    },
    {
        "name": "insight-print-config",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-print-config",
        "paths": ["src/backend/libs/insight-print-config"],
    },
    {
        "name": "analytics",
        "lang": "rust",
        "root": "src/backend",
        "package": "analytics",
        # DB-backed integration tests: the CI rust job provisions a MariaDB
        # service, runs `analytics migrate` once up front, then runs the
        # `#[ignore]`d live_tests (INTEGRATION_TESTS_MARIADB_URL). live_ch
        # additionally provisions a ClickHouse for the CH-gated live tests
        # (INTEGRATION_TESTS_CLICKHOUSE_URL — see cf/insight#1564).
        "live_db": True,
        "live_ch": True,
        # A dependent run tests without coverage: the plain step must also run the live suites.
        "include_ignored": True,
        # llvm-cov reports every instrumented file, including path-dependency
        # crates (insight-clickhouse) compiled into this binary. Those crates are
        # their OWN components with their own coverage jobs — counting them here
        # would let this service's report drag their number down to whatever this
        # service happens to exercise. Scope the report to this service's code.
        # insight-v3-core is linked as a second gear and reports in its own job.
        "cover_ignore_regex": "src/backend/(libs|services/insight-v3-core)/",
        "paths": ["src/backend/services/analytics", "docs/components/backend/analytics/openapi.json"],
    },
    # cover=False: readiness and real ClickHouse migration/insert behavior are
    # exercised by the live shell test below rather than llvm-cov. Formatting,
    # Clippy, package tests, and the live test still gate every service change.
    {
        "name": "insight-v3-core",
        "lang": "rust",
        "root": "src/backend",
        "package": "insight-v3-core",
        "cover": False,
        "live_ch": True,
        # The definition store is MariaDB. The live test boots the analytics binary
        # that hosts this gear, so it also needs the analytics database.
        "live_db": True,
        "live_db_name": "insight_v3",
        "live_db_extra": ["analytics"],
        "migrate": "services/insight-v3-core/tests/migrate.sh",
        # The alert store and schedule suites are `#[ignore]`d on
        # INTEGRATION_TESTS_MARIADB_URL / INTEGRATION_TESTS_REDIS_URL, which
        # the job exports after starting both containers; without this flag a
        # plain `cargo test` would never run them.
        "include_ignored": True,
        "live_test": "services/insight-v3-core/tests/ci.sh",
        # INVARIANT: a test in this crate compares range-grains.json with the bucket grains of
        # the service. This entry runs that test when a change edits only the JSON file.
        "paths": [
            "src/backend/services/insight-v3-core",
            # The live test boots the gear in the analytics binary with this config.
            "src/backend/services/analytics/src/main.rs",
            "src/backend/services/analytics/config",
            "docs/components/backend/insight-v3-core/openapi.json",
            "src/frontend/src/lib/custom/range-grains.json",
        ],
    },
    # cover=False: the api/ and repository layers are still thin on tests, so the
    # 80% gate would block every change to this crate rather than the ones that
    # deserve blocking. fmt + clippy + tests run and gate the pipeline meanwhile.
    # Revisit once those layers carry suites of their own (#1753).
    {
        "name": "identity-resolution",
        "lang": "rust",
        "root": "src/backend",
        "package": "identity-resolution",
        "cover": False,
        # DB-backed migration/bootstrap tests: the CI rust job provisions a
        # MariaDB (database `identity` — this service owns that schema), runs
        # `identity-resolution migrate` up front, then `cargo test` with
        # INTEGRATION_TESTS_MARIADB_URL set (the live tests re-run the
        # migrator to prove idempotency and skip cleanly when unset).
        "live_db": True,
        "live_db_name": "identity",
        "live_ch": True,
        "cover_ignore_regex": "src/backend/libs/",
        "paths": [
            "src/backend/services/identity-resolution",
            "docs/components/backend/identity-resolution/openapi.json",
        ],
    },
    {
        "name": "connectors",
        "lang": "rust",
        "root": "src/backend",
        "package": "connectors",
        "live_db": True,
        "live_db_name": "connectors",
        "live_ch": True,
        "include_ignored": True,
        "cover": False,
        "paths": [
            "src/backend/services/connectors",
            "docs/components/backend/connectors/openapi.json",
            "src/ingestion/scripts/migrations/20260827000000_connector-sync-history.sql",
            "deploy/gitops/system/grafana/values.yaml",
            CONNECTOR_RESOURCE_FIXTURE,
        ],
    },
    # git-cli-proxy shells out to the git CLI; its integration tests build
    # fixture repos with `git init` + file:// origins in tempdirs (hermetic —
    # the CI runner's git suffices, no service container).
    {
        "name": "git-cli-proxy",
        "lang": "rust",
        "root": "src/backend",
        "package": "git-cli-proxy",
        "paths": ["src/backend/services/git-cli-proxy", "docs/components/backend/git-cli-proxy/openapi.json"],
        "cover_ignore_regex": "src/backend/libs/",
    },
    # routegen is the build-time gateway config compiler (gateway DESIGN
    # DD-GW-02); fmt + clippy + coverage run here. Golden + rejection tests cover
    # the emitter/validator; tests/cli.rs drives the built binary end to end
    # (output, --check, failure paths) so main.rs is covered too. The gateway.yml
    # workflow additionally runs nginx -t on the emitted config.
    {
        "name": "routegen",
        "lang": "rust",
        "root": "src/backend",
        "package": "routegen",
        "paths": ["src/backend/tools/routegen"],
    },
    # cover=False: the authenticator's security-critical
    # flow (OIDC login, sessions, cookie->JWT exchange) is proven by the e2e
    # login-loop, which drives the server as a SEPARATE process — so it can't
    # feed `cargo llvm-cov` (that instruments the test binary, not a spawned
    # server). Only the pure-logic unit tests (cookie/jwt/cache-control/config)
    # would count, gating the crate far below the 80% line. Tests + lint still
    # run and gate the pipeline.
    {
        "name": "authenticator",
        "lang": "rust",
        "root": "src/backend",
        "package": "authenticator",
        "cover": False,
        # Linked dependency crates (authenticator-sdk, workspace libs/plugins)
        # self-report in their own jobs; scope this component to its own code.
        "cover_ignore_regex": "src/backend/(libs|plugins)/",
        "live_db": True,
        "live_db_name": "authenticator",
        # Not include_ignored: the tests/e2e_* suites need the run-e2e.sh stack.
        # INVARIANT: every #[ignore]d test of the binary needs only MariaDB and Redis.
        "live_test": "E2E_REDIS_URL=$INTEGRATION_TESTS_REDIS_URL MCP_TEST_REDIS_URL=$INTEGRATION_TESTS_REDIS_URL cargo test -p authenticator --bin authenticator -- --ignored",
        "paths": ["src/backend/services/authenticator", "docs/components/backend/authenticator/openapi.json"],
    },
    # authenticator-sdk is the inter-gear contract crate (a trait + models, no
    # runtime logic to exercise); lint + build only.
    {
        "name": "authenticator-sdk",
        "lang": "rust",
        "root": "src/backend",
        "package": "authenticator-sdk",
        "cover": False,
        "paths": ["src/backend/libs/authenticator-sdk"],
    },
    {
        "name": "sonarqube",
        "lang": "python",
        "root": "src/ingestion/connectors/quality/sonarqube",
        "cov_package": "source_sonarqube",
        "paths": ["src/ingestion/connectors/quality/sonarqube"],
    },
    {
        "name": "hubspot",
        "lang": "python",
        "root": "src/ingestion/connectors/crm/hubspot",
        "cov_package": "source_hubspot",
        "paths": ["src/ingestion/connectors/crm/hubspot"],
    },
    {
        "name": "bamboohr",
        "lang": "python",
        "root": "src/ingestion/connectors/hr-directory/bamboohr",
        "cov_package": "source_bamboohr",
        "paths": ["src/ingestion/connectors/hr-directory/bamboohr"],
    },
    {
        "name": "active-directory",
        "lang": "python",
        "root": "src/ingestion/connectors/hr-directory/active-directory",
        "cov_package": "source_active_directory",
        "paths": ["src/ingestion/connectors/hr-directory/active-directory"],
    },
    {
        "name": "claude-team-invoices",
        "lang": "python",
        "root": "src/ingestion/connectors/ai/claude-team-invoices",
        "cov_package": "source_claude_team_invoices",
        "paths": ["src/ingestion/connectors/ai/claude-team-invoices"],
    },
    {
        "name": "slack",
        "lang": "python",
        "root": "src/ingestion/connectors/collaboration/slack",
        "cov_package": "source_slack",
        "paths": ["src/ingestion/connectors/collaboration/slack"],
    },
    {
        "name": "outlook-calendar",
        "lang": "python",
        "root": "src/ingestion/connectors/collaboration/outlook-calendar",
        "cov_package": "source_outlook_calendar",
        "paths": ["src/ingestion/connectors/collaboration/outlook-calendar"],
    },
    # Deploy-time ClickHouse schema tooling (the migration Job's Python half).
    # Owning the whole scripts/ tree means a change anywhere in it re-runs these
    # tests. Shell scripts in the same tree have no measured lines.
    {
        "name": "ingestion-scripts",
        "lang": "python",
        "root": "src/ingestion/scripts",
        "cov_package": "load_field_value_map",
        # The live field-value-map tests run against a real ClickHouse
        # (INGESTION_SCRIPTS_TEST_CH_URL) and skip without one.
        "live_ch": True,
        # The ClickHouse is a container, and the small runner has no Docker.
        "runner": "large",
        "paths": ["src/ingestion/scripts"],
    },
    # Mock-server test rig for NOCODE connectors (feature-connector-mock-tests),
    # split into two CI jobs: the harness's own
    # unit tests (meta/) and the per-connector mock suites. Both measure the
    # connector_tests package; the harness component owns its paths, so at the
    # gate both jobs' Cobertura reports merge into connector-tests-harness
    # (max hits per line) while connector-mock-tests gates on test results only.
    # `triggered_by` keeps them mutually in the matrix: a harness change must
    # re-run the suites that consume it, and a suite change alone must not
    # leave the merged coverage judged without the meta tests' share.
    # Line coverage measures the harness — declarative YAML manifests have no
    # first-party lines; a connector's behavioral coverage is the spec's stream
    # matrix.
    {
        "name": "connector-tests-harness",
        "lang": "python",
        "root": "src/ingestion/tests/connectors",
        "cov_package": "connector_tests",
        "pytest_args": "--meta-only",
        "triggered_by": ["connector-mock-tests"],
        "paths": ["src/ingestion/tests/connectors"],
    },
    # cover=False (mirrors the rust flag): the suites job still runs and
    # uploads its Cobertura — those lines merge into connector-tests-harness at
    # the gate — but every file it measures lives under the harness paths, so
    # this component itself never has measured lines and must not be in the
    # gate's --require set (it would always look like a missing report).
    {
        "name": "connector-mock-tests",
        "lang": "python",
        "root": "src/ingestion/tests/connectors",
        "cov_package": "connector_tests",
        "pytest_args": "--suites-only",
        "cover": False,
        # 20-40 minutes, unlike every other Python suite (under a minute).
        "runner": "large",
        "triggered_by": ["connector-tests-harness"],
        # Every nocode connector that ships a tests/ suite belongs here, or a
        # change to that connector does not re-run its own mock tests. CDK
        # connectors with suites (hubspot, bamboohr, …) are covered by
        # their own components instead.
        "paths": [
            "src/ingestion/connectors/task-tracking/jira",
            "src/ingestion/connectors/task-tracking/youtrack",
            "src/ingestion/connectors/git/github",
            "src/ingestion/connectors/git/bitbucket-cloud",
            "src/ingestion/connectors/git/gitlab",
            "src/ingestion/connectors/git/github-directory",
            "src/ingestion/connectors/collaboration/zoom",
            "src/ingestion/connectors/dev-portal/compass",
            "src/ingestion/connectors/quality/allure",
            "src/ingestion/connectors/support/zendesk",
            "src/ingestion/connectors/testing/mock",
        ],
    },
    # The sample-data seeder. Its pytest suite otherwise runs only inside the
    # seed image build (release-** PRs / main pushes), while dependabot bumps
    # its pinned deps on ordinary PRs — those need the suite as a PR gate.
    # collect=False (and cover=False, mirroring the rust no-cover crates): the
    # CLI/DB shells are exercised by seeding a real stand, not by unit tests,
    # so a Cobertura upload would gate the component below the overall minimum.
    {
        "name": "insight-seed",
        "lang": "python",
        "root": "src/ingestion/tools/seed",
        "cov_package": "insight_seed",
        "cover": False,
        "collect": False,
        "paths": ["src/ingestion/tools/seed", "docker-compose.yml"],
    },
    # `src/frontend/helm` falls under this path but has no measured lines, so it
    # never moves the number.
    {"name": "frontend", "lang": "js", "root": "src/frontend", "paths": ["src/frontend"]},
]


def component_for(rel_path: str, components: list[dict] = COMPONENTS) -> str | None:
    """Return the name of the component owning rel_path (longest-prefix match),
    so a nested path attaches to the most specific component, or None."""
    best, best_len = None, -1
    for comp in components:
        for p in comp["paths"]:
            p = p.rstrip("/")
            if (rel_path == p or rel_path.startswith(p + "/")) and len(p) > best_len:
                best, best_len = comp["name"], len(p)
    return best
