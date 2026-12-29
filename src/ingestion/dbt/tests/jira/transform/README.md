# Jira field-history transformation tests

What these prove that nothing else does: given a field catalogue, an issue's
current JSON and its changelog, the models produce **exactly** the journal rows
they should. Real dbt, real ClickHouse, no stubs.

```text
bronze_jira.jira_fields          the field's metadata
bronze_jira.jira_issue           the value the issue holds now
bronze_jira.jira_issue_history   the changelog items
        │
        │  dbt run --select +jira__field_history_derived +jira__task_field_text
        │                  +jira__task_field_unclassified
        ▼
staging.jira__field_history_derived      asserted row by row
```

`dbt run`, not `dbt build`: `build` interleaves the singular tests, and some
scenarios deliberately make an invariant fail — one holds a value the issue does
not, because a clearing event is missing and that must stay visible. Hiding it
would be worse than a red test. Invariants are asserted per scenario instead,
through `scenario.invariants_hold()` and `scenario.round_trip_holds()`: one
`dbt test --select tests/jira --store-failures` runs once for each state of the
warehouse, at the first check after a write, and each scenario reads the stored failing rows of its own `insight_source_id`. A test
whose rows carry no source (the literal `*_fixtures` tests, the catalogue key
formula, a NULL identity column) fails every scenario. `scenario.failing_rows(test)`
returns the rows themselves.

The selector covers the journal, the side table and their ancestors, including
availability and project-visibility snapshots used by link key resolution.
Link scenarios can seed `jira_issue_census` and `jira_project_visibility` and
build repeatedly to test visibility gaps. Exclusive scenarios clear these
snapshots and the retained link snapshot alongside bronze; repeated builds of
one scenario preserve them, including builds with `--full-refresh`.
`test_invariants.py` builds the full pipeline selector alone, to catch models
that work alone but break the chain. Modules that seed the comment
and worklog streams (`comments=`, `worklogs=`, rows from the `comment` and
`worklog` builders) add `LIFECYCLE_SELECTOR` or `+jira__comment_state`.

`test_missing_tenant.py` proves the other half of tenant isolation. Every model
reads its Bronze tenant through `bronze_tenant()`, so it fails to build over a
NULL, empty or non-UUID tenant, naming itself, including the ones that INNER JOIN
on the tenant (a view fails when read); with
`--vars '{bronze_tenant_on_invalid: warn}'` it builds and `not_empty` reports the
row, except where an INNER JOIN on the tenant cannot match the empty value.

Bronze is created by the Airbyte destination from the Jira connector's own
catalogue, through the same scripts `bootstrap-db.sh` uses — so the tables carry
production's engines and types, including the ReplacingMergeTree shape, because
they are what a first sync would leave. `docker`, mikefarah `yq` v4 and `jq`
have to be on `PATH`; the connector is declarative, so nothing is built.

## Run it

Two commands. The first is a throwaway ClickHouse on the pinned version, the
second the pinned dbt plus this suite's own deps.

```bash
. src/ingestion/scripts/bootstrap-db/pins.env
docker run -d --name jira-dbt-test -p 18124:8123 \
  -e CLICKHOUSE_USER=insight -e CLICKHOUSE_PASSWORD=insight \
  -e CLICKHOUSE_DB=insight -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 \
  "$CLICKHOUSE_SERVER_IMAGE"
```

```bash
. src/ingestion/scripts/bootstrap-db/pins.env
python3.12 -m venv /tmp/jira-dbt-venv
/tmp/jira-dbt-venv/bin/pip install "dbt-core==$DBT_CORE_VERSION" "dbt-clickhouse==$DBT_CLICKHOUSE_VERSION" -r src/ingestion/dbt/tests/jira/transform/requirements.txt
```

```bash
cd src/ingestion/dbt/tests/jira/transform
CLICKHOUSE_HOST=127.0.0.1 CLICKHOUSE_HTTP_PORT=18124 \
CLICKHOUSE_CONTAINER_HOST=host.docker.internal \
CLICKHOUSE_USER=insight CLICKHOUSE_PASSWORD=insight \
/tmp/jira-dbt-venv/bin/pytest -q
```

To run the suite on several workers, start one ClickHouse for each worker and
give all their ports in `CLICKHOUSE_HTTP_PORT`, separated by commas. Worker
`gwN` uses the port at position N. Then add
`-n <workers> --dist loadgroup --max-worker-restart=0` to the `pytest` command.
The suite marks the declared scenarios as one xdist group and each phased group
as another; `loadgroup` keeps a group on one worker, because a group shares its
builds. The other tests of a module go to one worker, so a module-scoped
fixture is set up once.
`--max-worker-restart=0` stops the run when a worker crashes: a replacement
worker gets the next id, and no server has its port. Give each server at least
3 GB: an idle server uses about 1 GB.

`CLICKHOUSE_CONTAINER_HOST` is how the destination's container reaches the same
server: a loopback address is the host's, not the container's. The value above is
Docker Desktop's; on Linux use the bridge gateway
(`docker network inspect bridge -f '{{ (index .IPAM.Config 0).Gateway }}'`).

There are no connection defaults. A suite that falls back to localhost either
tests nothing or writes into somebody's warehouse, and both look like a pass.

The suite invokes dbt in its own process, importing it from the interpreter
running pytest — so the venv's `pytest` above is what pins the adapter, and the
`dbt` on a developer machine, which may be a Fusion preview that cannot build
against dbt-clickhouse, never enters into it.

## Writing a test

`helpers.py` supplies the builders, named after what Jira calls things, and
`@case` declares the bronze the test reads:

```python
@case(
    fields=[field("customfield_10001", name="Story Points", schema_type="number")],
    issues=[issue("TST-1", fields={"customfield_10001": 5})],
    events=[
        event(
            "TST-1", 101, "2026-01-06T10:00:00", [item("customfield_10001", frm="3", frm_str="3", to="5", to_str="5")]
        )
    ],
)
def test_the_rule_it_states(scenario: Scenario) -> None:
    assert scenario.states("customfield_10001") == [["3"], ["5"]]
```

Two habits worth keeping:

- **Assert the whole journal, not the presence of a row.** A row that appears
  when it should not is the same defect as one that is missing — the replaced
  pipeline emitted a row for every hand-listed field whether the issue had it
  or not.
- **A key absent from `fields` and a key present with `None` are different
  states**, and the models must keep them apart: the first says the field is
  not in this issue's configuration, the second that it applies and is unset.
  Reach for the one the scenario means.

### Why the scenarios share a build

A build costs about fifteen seconds whatever it builds. Almost none of that is
the data: `dbt-clickhouse` materializes a table as `CREATE TABLE … EMPTY AS
(query)` followed by `INSERT … (query)`, so the query is analysed twice, and
analysing this one takes about seven seconds on zero rows — its CTEs are
inlined at each of their uses, and 1070 lines of SQL become 150 query-tree
nodes. The suite's runtime is therefore the NUMBER of builds, not their content.

So the session's `@case` scenarios, from every module, are seeded together and
built once, with the union of the modules' `SELECTOR`s and each case's own
`selector=`. `@case` takes any stream `scenario.seed` takes; a stream may be a
function, called when the batch is seeded, for rows relative to the current time.
The scenarios do not see each other: every model in the chain carries
`insight_source_id` through its joins and windows, and each scenario is seeded
under one of its own (`jira-transform-test-<module>-<test>`). A scenario that
needs several sources seeds them as `f"{SOURCE_ID}-<suffix>"`; the suffix is kept.
The declared scenarios run before every other test, so no exclusive test truncates
their bronze in between. If the shared build fails, each module's scenarios are
built on their own, so the failure names the module whose bronze breaks it.
`test_shared_build.py` still fails then: a break that only the combined bronze
causes does not pass.

Tests that build more than once can use `@phased`, replacing each
`scenario.build(...)` with `yield Build(...)`. The items of a phased group run
together, each under its own source id, sharing one build per phase. The group is
the module, or `@phased(group="...")` names one that spans modules: `rebuild` for
two full refreshes, `incremental` for a full refresh followed by incremental
runs. At each step every pending `Build` must agree, including selector, refresh
mode and vars; an item that finishes early drops out. Between phases, seed through
`scenario.seed` and scope any write to `scenario.source`. Do not seed `jira_fields`
before a phase that builds `jira__field_history_derived`. The catalogue fingerprint
and the version floor cover every source. One new field turns the incremental run
of every member into a rebuild. Failures are reported
on each affected item; `-k` limits the group to selected items.

**Omit both decorators when the scenario cannot share.** It then gets bronze
to itself and seeds and builds as it likes. These scenarios need it:

- the scenario rewrites a whole bronze table half way through or needs
  incompatible build phases or a dbt call other than `build`, or writes through
  `warehouse.insert` or `warehouse.execute` to rows outside `scenario.source`;
- it expects a build to FAIL;
- it needs dbt vars or DDL that change what every other scenario's build does,
  or asserts a property of the whole warehouse (`system.query_log`,
  `system.tables`, an empty table).

A build is a full refresh unless a test passes `full_refresh=False`, which runs
the journal the way the nightly pipeline does: only the issues bronze touched
since the previous build are recomputed. `test_incremental_recompute.py` is
where that distinction is the subject; everywhere else the full refresh keeps a
scenario independent of the one before it.

## The other tests in this directory

The `.sql` files one level up are dbt singular tests, run by
`dbt test --select tests/jira` against any warehouse:

- `assert_jira_field_*_fixtures` — unit tests over literal fixtures, one case
  per macro branch. They touch no table.
- `assert_jira_field_history_round_trip` — replays each field's newest state and
  requires it to equal the value the issue holds. This is the invariant that
  catches a shape rule which is wrong for some *other* Jira instance.
- `assert_jira_field_kind_covers_catalogue` — fails on any unclassified field.

Most of them also carry `connector_quality` + `jira`, so they run after every
Jira sync on an installation. Seven are CI-only and carry `ci_only` instead: the five
`*_fixtures` tests, which read no table, and
`assert_jira_field_history_key_is_issue_keyed` and
`assert_jira_catalogue_first_seen_key_is_one_pair`, which only a code change can
break: the journal is rebuilt from bronze, and the catalogue key is computed from
the tenant-and-source pair it names. The catalogue itself is retained across runs
and cannot be recomputed, but its rows cannot change the key formula.

The macros themselves are documented in [`../../../macros/jira/README.md`](../../../macros/jira/README.md).
