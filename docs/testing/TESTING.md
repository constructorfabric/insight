# Testing Strategy

Insight is tested **shift-left**: contributors run the majority of checks locally before opening a PR. The strategy has
two axes — **levels** (what a test proves) and **environments** (where it runs). Several tests can share a level.

Entry points: `./dev-compose.sh test-stand` (raises a compose stand and runs the suites under `tests/`),
`scripts/ci/*` (coverage + spec gates), and the standard per-language tools (`cargo`, `pytest`).

The [mock source and Airbyte API fault proxy guide](SCHEDULING-HARNESS.md)
documents the implemented harness and planned plain pytest scenarios for the
`connectors` service's apply-on-save, 60-second drift correction and bash reconcile
schedule reader, plus capacity tests through Airbyte.

---

## 1. Test pyramid

| Level | Scope | Tooling | Runs in |
|---|---|---|---|
| **Unit** | One function / module in isolation | `cargo test`, `pytest`, `vitest` | CI (every PR) |
| **Integration** | Components against real stores; the API contract | Testcontainers · dbt tests · OpenAPI-drift + metric-coverage · API & metric rig | CI (every PR) |
| **E2E** | The whole system through its real surfaces | ingestion (Airbyte → Argo) · chart install + smoke · compose-stand suite (API contract + UI journeys, Playwright) | CI (smoke, 2 required compose-stand checks, skipped on pull requests) · Test (full) · Beta (shallow) |
| **Performance** | It stays fast under load | latency p50/95/99 · load · stress · soak | Test · Beta |

**Push tests down** — write each check at the lowest level that gives confidence; higher levels exist only for what
lower ones can't cover.

```sh
# fast local loop
cd src/backend && cargo test                        # Rust unit + integration (all services, incl. identity-resolution)
./dev-compose.sh test-stand minimal --pinned --instance=datapath # an instance of your own, identity seeded; drop --pinned if you changed src/backend
./dev-compose.sh test-stand test --tree=tests/datapath/metrics/ai --instance=datapath -q   # one metric class
```

---

## 2. Environments

A build is **promoted up** (CI → Test → Beta); a proven check is **gated down** (report-only in Test → blocking in CI).

| Environment | What it is | Trigger | Runs | Gates |
|---|---|---|---|---|
| **CI** | ephemeral, per-PR | every PR | Unit + Integration + smoke/BVT (5–15 min) | blocks merge |
| **Test** | long-lived, tracks `main` | merge + nightly | full regression — all levels, real orchestration | reports; files regressions |
| **Beta** | prod-parity, pre-release | release candidate | acceptance / shallow validation + soak/perf | gates the release |

● full · ◐ smoke/subset/shallow · ○ not run

| Level | CI | Test | Beta |
|---|:--:|:--:|:--:|
| Unit | ● | ● | ○ |
| Integration | ● | ● | ○ |
| E2E | ◐ | ● | ◐ |
| Performance | ○ | ● | ● |

---

## 3. Coverage

- Line-coverage threshold is **80 %** per component, plus **80 % on new code** (diff-cover).
- Enforced by `scripts/ci/coverage.py` over Cobertura reports: per-language jobs upload reports, the `coverage-gate`
  job judges them and writes a job-summary. The aggregate check is `CI gate`: it fails when `coverage-gate` or any
  other job of `ci.yml` does not succeed. `ci.yml` runs on each pull request and each merge-queue group. The
  `main` ruleset (Settings → Rules) lists the required checks.
- Only **changed** components are measured on a PR (`scripts/ci/changed.py`).
- A change to a CI file that no component owns (`ci.yml`, `scripts/ci/**`, the `ci-cache` action,
  `start-clickhouse.sh`) also runs the probe components listed in `CI_FILE_PROBES` in `scripts/ci/changed.py`,
  and a change to an entry in `scripts/ci/components.py` runs that component; the gate requires their reports.
- Both gates only see files present in a Cobertura report. A path excluded from a component's own coverage
  config is invisible to the new-code gate too — it is not scored zero, it is omitted. For the frontend that
  exemption covers the thin `src/routes/**` wrappers, generated files, and stories
  (`src/frontend/vitest.config.ts`).

---

## 4. Unit

- Every new public function / behaviour **must** have at least one unit test.
- Pure logic **must not** reach for a DB or the network — that belongs in Integration.

```sh
cd src/backend && cargo test                                 # Rust (use `cargo test -p identity-resolution` to scope)
cd src/ingestion/connectors/<domain>/<name> && pytest        # Python connector
cargo fmt --check && cargo clippy --all-targets              # lint
```

**CI:** `ci.yml` — fmt + clippy + coverage, per changed component. A changed backend crate also runs fmt, clippy and tests for each crate that depends on it. A change to `Cargo.lock`, `Cargo.toml` or `clippy.toml` in `src/backend` runs fmt, clippy and tests for every backend crate. Coverage stays on the changed crates only.

---

## 5. Integration

Components against a real store, and the API contract:

- **Testcontainers** — identity-resolution (Rust) against a real MariaDB.
- **Identity data path** — `tests/datapath/identity`: a connector's bronze reaching persons-seed, and an
  operator's correction surviving the seed run after it, read back as stand personas.
- **dbt data tests** — bronze → silver → gold model assertions.
- **Contract** — OpenAPI-drift + metric-coverage gates (every served `metric_key` is value-asserted or skip-listed).
- **Metric specs** — `tests/datapath/metrics`: seed bronze → dbt → ClickHouse gold → the analytics HTTP answer,
  read as a seeded persona of a compose stand the suite raised for itself (`test-stand minimal`).

> The data-path suite is **Integration, not E2E** — it seeds bronze directly (no orchestrators) and asserts at the
> API (no UI). The workflow file `e2e-bronze-to-api.yml` keeps its name because a required check is named after it.

```sh
./dev-compose.sh test-stand minimal --pinned --instance=datapath   # published backend images; drop --pinned if you changed src/backend
./dev-compose.sh test-stand test --tree=tests/datapath/metrics/tasks --instance=datapath -q
./dev-compose.sh test-stand down --instance=datapath   # full reset: volumes go too
```

Read-only metric scenarios marked `shared_dataset` are always prepared in batches, using
rows from their existing YAML fixtures. Each scenario keeps its own people, department and
connector source IDs. Task configuration follows the source, including source-derived census
keys. All marked scenarios form one batch, and the batch refuses two scenarios with overlapping
commit or content identities. The batch runs the real bronze-to-gold preparation once, then all
of its scenarios run their existing API assertions.

Preparation is automatic in local runs and CI; there is no mode flag. Unmarked and
state-changing tests require isolated preparation or a lead tenant of their own. All API assertions, dbt data tests and the
metric-coverage gate still run. Use one pytest process per stand. Add the `shared_dataset`
marker only to read-only person-metric scenarios; new fixture fields or configuration tables
require an isolation review.

A seed-and-read module marked `own_tenant` seeds and reads under a lead tenant of its own.
The minimal stand seeds 16 lead tenants, each with one lead who signs in. Up to 16 marked
modules share one bronze-to-gold preparation, and each module reads through its own lead.
Each lead tenant also has an admin operator. The run applies the bindings of a module through
the operator of its tenant. A marked module can also bind or detach an account during a test,
through the operator of its own tenant. Before each preparation, the run deletes the identity
rows that earlier modules left in the lead tenants, and keeps the seeded lead and operator.
Do not mark a module that carries a `NEIGHBOUR` or dbt test assertions across tenants.
A marked module can run a full refresh only of models that no other marked module reads.
The full refresh rebuilds these models for every tenant of the batch, so another reader gets
the rebuilt rows and not the batch build.

**Bronze DDL cache.** The destination creates bronze from every connector's `discover`. This takes minutes and
gives the same tables for the same tree. The first run dumps the DDL of every `bronze_*` database. Later runs
replay that dump. The key is a hash of the inputs that shape bronze:

- every file under `src/ingestion/connectors/` and `src/ingestion/scripts/bootstrap-db/` (pins, connector config,
  catalogue scripts)
- `src/ingestion/reconcile-connectors/python/compose_destination_config.py`
- `tests/lib/insight_datapath/bronze.py` and `bronze_cache.py`
- the ClickHouse image of `docker-compose.yml`
- `CLICKHOUSE_CLUSTER_MODE` and `CLICKHOUSE_CLUSTER_NAME`

The dump also records the ClickHouse version. A dump for another version is not used. Local dumps go to
`~/.cache/insight/bronze-ddl/`. Set `INSIGHT_BRONZE_DDL_CACHE` to another directory, or to `off` to run the
connectors each time. CI keeps the dumps on S3 (`.github/actions/ci-cache`); only a push to `main` writes them.
The two-tenant transform suites (`two-tenant-transform.yml`) replay the same dumps through
`src/ingestion/dbt/tests/bronze.py` and never write one.
When an input that shapes bronze is not in the key, the cache gives a stale shape. Add the input to `KEY_PATHS`
in `bronze_cache.py` and to `tests/datapath/meta/test_bronze_ddl_key.py`.

**CI:** `e2e-bronze-to-api.yml` — one shard per metric class plus one for identity, each on a minimal stand of
its own, and a blocking metric-coverage gate (`tests/lib/insight_datapath/metric_coverage.py`: every builtin
metric the catalogue serves is asserted by some spec). OpenAPI drift is a unit test in each service crate (`ci.yml`);
the HTTP contract lanes live on the deployed stand (`e2e-stand.yml`) with the endpoint coverage gate.

**CI:** `cluster-mode.yml` — the cluster rig (`src/ingestion/tests/cluster-rig`): the deploy hook, a connector's
bronze, its dbt build and the two warehouse-writing services on a two-replica ClickHouse and on a single node, plus
a warm upgrade and a standalone-to-cluster conversion. Merge queue only. The umbrella check "Cluster rig" is not
required: a red result does not stop a merge.

**CI:** `warm-upgrade.yml` — **non-required**: the base commit's deploy and last sync on a single node, then this
branch's `apply-ch-migrations.sh` and whole dbt graph, proving a contract change ships its heal (AGENTS.md,
"Warehouse contract changes"). Pull requests touching the warehouse path, every push to `main`.

---

## 6. E2E

- Real ingestion (Airbyte → Argo Workflows → bronze → API), the umbrella-chart deployment, and UI flows (Playwright,
  role + accessible-name locators — no accessibility or contrast checking).
- The **deployment smoke** (chart installs + rollout) runs post-merge on `main`. Full ingestion + UI run in
  **Test**; a **shallow acceptance validation** runs in **Beta**.
- Every user-facing surface **should** have at least one smoke assertion.
- A separate **compose-stand suite** (`tests/stand`, documented in `tests/stand/README.md`) drives a real Keycloak
  login and a set of browser journeys against the SPA, plus an API-contract suite — all against a local
  `docker-compose` stand seeded deterministically for tests (`src/ingestion/tools/seed`). Run it with
  `./dev-compose.sh test-stand up|test|down`. It asserts no metric VALUE against a declared expectation: the seed
  publishes none, and the suite that does assert values is the data-path rig in §5. It does reconcile every
  metric's drilldown evidence against that metric's own served value, which needs no declared expectation.

**CI:** `functional-k3s.yml` — ephemeral k3d install of the latest published chart: after a chart publication on `main`, and on pushes to `main` that touch `deploy/gitops/`. Runs share one concurrency group, so a newer run replaces a pending one.
Today it deploys published images and asserts the edge answers; a real smoke must also assert `/health` + a few
golden metrics.

**CI:** `e2e-stand.yml` — two **required** checks against the compose-stand suite: `api-smoke` (the HTTP
contract tests, no browser) and `ui-journeys` (the browser journeys, run host-side from the checkout).
Their jobs run only on a schedule or a manual dispatch. On pull requests and in the merge queue they are
skipped, and a skipped check passes.

---

## 7. Performance

- Query latency (p50/p95/p99), load, stress, soak/endurance.
- **Not** on PR — runs in **Test** (baselines / nightly) and **Beta** (prod-load + soak). Requires the metrics stack.
- **Fixture sizes** — which organisation sizes these run against, and how much data each holds per
  metric class: [`REFERENCE-ORGS.md`](REFERENCE-ORGS.md).

---

## 8. Before you open a PR

- [ ] `cargo test` / `pytest` green for touched components; `cd src/frontend && pnpm test:coverage:ci` for the frontend
- [ ] `cargo fmt --check` + `cargo clippy --all-targets` clean
- [ ] the affected `tests/datapath` shard green if you touched a metric, a gold view, identity resolution or the API
- [ ] new / changed code stays **≥ 80 %** covered
- [ ] a new `metric_key` is value-tested or skip-listed (metric-coverage gate)
- [ ] committed OpenAPI regenerated if the router changed (`(cd src/backend && cargo run -p <service> -- openapi) > docs/components/backend/<service>/openapi.json`)

---

## 9. Related

- `tests/datapath/` — the data-path suite (metric specs, identity lane) and `tests/lib/insight_datapath/`
- `tests/stand/README.md` — the compose-stand suite (API contract, UI journeys, metrics)
