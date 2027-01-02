# Data-quality checks

Each check is a singular dbt test: a SQL file that selects the **violating**
rows. A check passes when it returns zero rows. Checks cover silver tables and
gold views alike — gold tests read the `insight` views through the registered
`gold` source.

A scheduled run executes the opt-in catalog — the tests tagged `data_quality`
(`dbt test --selector data_quality --log-format json`, defined in
`selectors.yml`). A python post-step then reads dbt's `run_results.json` and
`manifest.json` and prints one JSON finding per check to stdout (a top-level
JSON object — `event="data_quality_finding"`) for the central log store, while
`store_failures` keeps the violating rows in an audit table for drill-down.
Checks are non-blocking (`severity=warn`), so a finding never fails the
pipeline. Untagged tests (including the generic
`not_null`/`unique`/`relationships` assertions) keep dbt's default `error`
severity and run under `dbt build` for build integrity; they are not part of
the scheduled run and don't emit findings. The runner and emitter live in
`charts/insight/templates/ingestion/data-quality-test.yaml`.

## Two catalogs

`data_quality` is the scheduled catalog above. It runs install-wide on its own
clock, so its checks may read **silver and gold only** — a check touching one
connector's bronze would error on a tenant where that connector is absent.

`connector_quality` is the per-connector catalog, for exactly the checks that
DO need a connector's own bronze or staging. They run in the `connector-checks`
step at the end of that connector's pipeline, where those tables exist because
the pipeline that built them is what invoked the step. The selector is an
INTERSECTION, `tag:connector_quality,tag:<connector-slug>`, so such a check
carries its connector's slug alongside the tag — without it the check matches
nothing. The runner is `charts/insight/templates/ingestion/connector-checks.yaml`
and it never fails the sync; findings emit in the same shape as the scheduled
catalog's.

An untagged singular test is in neither catalog and runs in no cluster at all.

## CI-only checks

A check that only makes sense over controlled inputs — a fixture table of
classifier cases, an invariant a transform suite asserts per scenario — carries
`tags=['ci_only']` instead of a catalog tag. That is honest only where a CI
suite selects the check's whole directory; today that is `tests/jira/`, which
the Jira transform suite runs with `dbt test --select tests/jira`.

`tests/datapath/meta/test_singular_tests_run_somewhere.py` enforces all of
this: every singular test outside `gold/` must be scheduled, run per sync with a
real connector slug, or be `ci_only` under a CI-selected directory. A
`ci_only` test never also carries a catalog tag. The guard's allowlist names
the tests that predate it and only shrinks.

## Adding a check

Create `tests/<domain>/assert_<subject>_<rule>.sql`. Pick the catalog first, per
the section above: `['data_quality']` for a check that reads silver or gold, and
`['connector_quality', '<connector-slug>']` for one that needs a connector's own
bronze or staging. The rest of the block is the same either way.

```sql
{{ config(
    tags=['data_quality'],           -- or ['connector_quality', '<connector-slug>']
    severity='warn',
    store_failures=true,
    meta={
        'title': 'Short human label',
        'domain': 'collab',            -- collab | git | task | ai | hr | gold | ...
        'category': 'physical_bound',  -- source_uniqueness | grain | physical_bound | freshness | ...
        'tier': 'error',               -- triage importance: info | warn | error
        'remediation': 'What to check / how to fix when this fires.'
    }
) }}
-- Select the rows that should not exist. One or more rows = a violation.
SELECT ...
FROM silver.class_...        -- or {{ source('gold', '<view>') }} for a gold view
WHERE <violating condition>
```

Conventions:

- **Tag it `data_quality`.** Only tagged tests run in the scheduled job. An
  untagged test is still a valid dbt test but won't be monitored. The tag is
  reserved for singular tests — never apply it to models, seeds or snapshots
  (the selector ignores them via `indirect_selection: empty`, so tagging one
  does nothing except mislead).
- **Read silver/gold only — never bronze.** Bronze is per-connector and may be
  absent, which would make the check error. A silver class is absent too until a
  connector that feeds it has synced: look it up with `load_relation(ref(...))`
  and leave it out when it is not there. Checks that need bronze (e.g.
  silver-to-bronze traceability) belong to the per-connector catalog:
  `['connector_quality', '<connector-slug>']`.
- **No `LIMIT`.** The row count is the violation count; `store_failures` keeps
  every offending row, and samples are taken at read time from the audit table.
- **`severity`** is the build gate: `warn` (advisory, non-blocking) or `error`
  (blocks the run). Default to `warn`; use `error` only when a violation must
  stop the pipeline.
- **`meta.tier`** is independent of the gate — how alarming a violation is to a
  human, surfaced in the finding regardless of the gate. Only `tier: error`
  findings raise a Grafana alert (rule `insight-dq-finding` in
  `deploy/gitops/system/grafana/values.yaml`); `warn` and `info` stay log-only.
- Register any new gold view in `silver/_shared/gold_sources.yml` before
  referencing it with `source('gold', '<view>')`.
- Read `ReplacingMergeTree` tables with `FINAL` (or the project's dedup pattern)
  so transient duplicates don't show up as false violations.

The emitted finding's fields are documented in the python emitter,
`src/ingestion/scripts/data_quality_findings.py`.

A finding names one tenant (`tenant_id`). For a failing check, the emitter
counts the rows of the audit relation per `insight_tenant_id` and writes one
finding for each tenant. Every tenant of the install (`INSIGHT_TENANTS`, from
the chart `tenants` list and the install tenant) gets a finding. A tenant with
no failing rows, and every tenant of a passing check, gets a passing finding,
so its alert resolves on the next run. A check whose rows have no
`insight_tenant_id` column reports the install tenant. Select
`insight_tenant_id` in a new check when its rows have one. The alert
`insight-dq-finding` fires per check and tenant.
