"""The tenant delete plans a step for every relation that holds rows of the tenant, and no other."""

from __future__ import annotations

import uuid

import pytest
from tenant_delete_plan import (
    Action,
    ForeignKey,
    Line,
    PlanError,
    Server,
    Step,
    Table,
    clickhouse_condition,
    clickhouse_steps,
    dataset_registries,
    dataset_tables_query,
    mariadb_condition,
    mariadb_steps,
    mixed,
    refusal,
    removing_owned_tables,
    report,
)
from tenant_stores import Entry, Relation, Standard, Store, StoreClass, load

TENANT_A = uuid.UUID("aaaaaaaa-0000-4000-8000-00000000000a")
TENANT_B = uuid.UUID("bbbbbbbb-0000-4000-8000-00000000000b")

CH_STANDARD = Standard(column="insight_tenant_id", types=("String", "UUID"))
MARIA_STANDARD = Standard(column="insight_tenant_id", types=("binary(16) NOT NULL",))


def _entry(**fields: object) -> Entry:
    return Entry.model_validate(fields)


def _table(name: str, kind: str, **columns: str) -> Table:
    database, _, table = name.partition(".")
    return Table(Relation(database, table, columns), kind)


@pytest.mark.parametrize(
    ("known", "suspended", "expected"),
    [
        pytest.param([TENANT_A], [TENANT_A], None, id="single-suspended"),
        pytest.param([TENANT_B], [TENANT_B], "is not in the chart", id="unknown"),
        pytest.param([], [], "is not in the chart", id="no-tenants"),
        pytest.param([TENANT_A], [], "is not suspended", id="not-suspended"),
        pytest.param([TENANT_A, TENANT_B], [TENANT_A], None, id="multi-tenant"),
        pytest.param([TENANT_A, TENANT_B], [TENANT_B], "is not suspended", id="multi-tenant-other-suspended"),
    ],
)
def test_the_chart_allows_a_delete_only_of_a_suspended_tenant(
    known: list[uuid.UUID], suspended: list[uuid.UUID], expected: str | None
) -> None:
    found = refusal(TENANT_A, known, suspended)

    if expected is None:
        assert found is None
    else:
        assert found is not None and expected in found, f"{expected!r} not in {found!r}"


PRESENTATION = Step(Server.CLICKHOUSE, "presentation.p", Action.BLOCKER, "1", 4390)
DATASET = Step(Server.CLICKHOUSE, "insight_datasets.ds_a", Action.DELETE, f"`insight_tenant_id` = toUUID('{TENANT_A}')")


@pytest.mark.parametrize(
    ("known", "lines", "expected"),
    [
        pytest.param([TENANT_A], [Line(PRESENTATION, 3)], None, id="single-tenant-keeps-blocker-rows"),
        pytest.param([TENANT_A, TENANT_B], [Line(PRESENTATION, 0), Line(DATASET, 2)], None, id="empty-blocker"),
        pytest.param([TENANT_A, TENANT_B], [Line(PRESENTATION, 3)], "presentation.p (#4390)", id="blocker-rows"),
    ],
)
def test_a_multi_tenant_delete_refuses_only_rows_it_cannot_separate(
    known: list[uuid.UUID], lines: list[Line], expected: str | None
) -> None:
    found = mixed(lines, known)

    if expected is None:
        assert found is None
    else:
        assert found is not None and expected in found and "2 tenants" in found, found
        assert "insight_tenant_id column" in found and "deletes the rows of every tenant" in found, found


@pytest.mark.parametrize(
    ("column_type", "expected"),
    [
        ("String", f"lower(`c`) = '{TENANT_A}'"),
        ("LowCardinality(String)", f"lower(`c`) = '{TENANT_A}'"),
        ("Nullable(String)", f"lower(`c`) = '{TENANT_A}'"),
        ("LowCardinality(Nullable(String))", f"lower(`c`) = '{TENANT_A}'"),
        ("UUID", f"`c` = toUUID('{TENANT_A}')"),
        ("Nullable(UUID)", f"`c` = toUUID('{TENANT_A}')"),
    ],
)
def test_a_clickhouse_tenant_column_is_compared_in_its_own_type(column_type: str, expected: str) -> None:
    assert clickhouse_condition("c", column_type, TENANT_A) == expected


@pytest.mark.parametrize(
    ("column_type", "expected"),
    [
        ("binary(16) NOT NULL", f"`c` = UNHEX('{TENANT_A.hex}')"),
        ("binary(16) NULL", f"`c` = UNHEX('{TENANT_A.hex}')"),
        ("varchar(64) NOT NULL", f"LOWER(`c`) = '{TENANT_A}'"),
    ],
)
def test_a_mariadb_tenant_column_is_compared_in_its_own_type(column_type: str, expected: str) -> None:
    assert mariadb_condition("c", column_type, TENANT_A) == expected


@pytest.mark.parametrize("column_type", ["UInt64", "Array(String)"])
def test_a_tenant_column_of_an_unknown_type_stops_the_delete(column_type: str) -> None:
    with pytest.raises(PlanError):
        clickhouse_condition("c", column_type, TENANT_A)


def test_no_condition_names_another_tenant() -> None:
    for condition in (
        clickhouse_condition("c", "String", TENANT_A),
        clickhouse_condition("c", "UUID", TENANT_A),
        mariadb_condition("c", "binary(16) NOT NULL", TENANT_A),
        mariadb_condition("c", "varchar(64) NOT NULL", TENANT_A),
    ):
        assert str(TENANT_B) not in condition and TENANT_B.hex not in condition, condition


CH_STORE = Store(
    standard=CH_STANDARD,
    exceptions=(
        _entry(database="silver", table="contract_version", **{"class": "install"}),
        _entry(
            database="bronze_*",
            table="*",
            **{"class": "tenant"},
            column="insight_tenant_id",
            types=["Nullable(String)"],
        ),
        _entry(database="presentation", table="*", **{"class": "blocker"}, issue=4390),
        _entry(database="dbt_test__audit", table="*", **{"class": "transient"}),
    ),
)


@pytest.mark.parametrize(
    ("table", "expected"),
    [
        pytest.param(
            _table("silver.class_a", "ReplacingMergeTree", insight_tenant_id="String"),
            (Action.DELETE, f"lower(`insight_tenant_id`) = '{TENANT_A}'"),
            id="standard-string",
        ),
        pytest.param(
            _table("identity.persons", "ReplicatedMergeTree", insight_tenant_id="UUID"),
            (Action.DELETE, f"`insight_tenant_id` = toUUID('{TENANT_A}')"),
            id="standard-uuid",
        ),
        pytest.param(
            _table("bronze_x.s", "MergeTree", insight_tenant_id="Nullable(String)"),
            (Action.DELETE, f"lower(`insight_tenant_id`) = '{TENANT_A}'"),
            id="bronze",
        ),
        pytest.param(_table("gold.v", "View", insight_tenant_id="String"), None, id="view"),
        pytest.param(_table("silver.contract_version", "View", version="UInt32"), None, id="install"),
        pytest.param(_table("presentation.p", "MergeTree", id="String"), (Action.BLOCKER, "1"), id="blocker"),
        pytest.param(
            _table("presentation.t", "MergeTree", insight_tenant_id="String"),
            (Action.DELETE, f"lower(`insight_tenant_id`) = '{TENANT_A}'"),
            id="blocker-database-with-standard-column",
        ),
        pytest.param(_table("dbt_test__audit.t", "MergeTree", id="String"), (Action.DROP, "1"), id="transient"),
    ],
)
def test_each_clickhouse_relation_gets_the_step_its_class_needs(
    table: Table, expected: tuple[Action, str] | None
) -> None:
    steps = clickhouse_steps(CH_STORE, [table], TENANT_A)

    assert [(step.action, step.where) for step in steps] == ([expected] if expected else [])


@pytest.mark.parametrize(
    "table",
    [
        pytest.param(_table("silver.orphan", "MergeTree", id="String"), id="uncatalogued"),
        pytest.param(_table("silver.mem", "Memory", insight_tenant_id="String"), id="engine-without-delete"),
        pytest.param(_table("silver.n", "MergeTree", insight_tenant_id="Nullable(String)"), id="wrong-type"),
    ],
)
def test_a_clickhouse_relation_the_delete_cannot_place_stops_it(table: Table) -> None:
    with pytest.raises(PlanError):
        clickhouse_steps(CH_STORE, [table], TENANT_A)


MARIA_STORE = Store(
    standard=MARIA_STANDARD,
    exceptions=(
        _entry(database="*", table="seaql_migrations", **{"class": "install"}),
        _entry(
            database="analytics",
            table="metric_sources",
            **{"class": "builtin"},
            column="tenant_id",
            types=["binary(16) NULL"],
        ),
        _entry(
            database="analytics",
            table="metric_definitions",
            **{"class": "builtin"},
            column="tenant_id",
            types=["binary(16) NULL"],
        ),
        _entry(
            database="analytics",
            table="metric_source_measures",
            **{"class": "child"},
            parent="analytics.metric_sources",
        ),
        _entry(
            database="analytics",
            table="metric_definition_inputs",
            **{"class": "child"},
            parent="analytics.metric_definitions",
        ),
        _entry(
            database="connectors",
            table="ingestion_runs",
            **{"class": "tenant"},
            column="tenant",
            types=["varchar(64) NOT NULL"],
        ),
        _entry(
            database="connectors",
            table="ingestion_stage_attempts",
            **{"class": "child"},
            parent="connectors.ingestion_runs",
        ),
        _entry(database="connectors", table="schedule_view", **{"class": "child"}, parent="connectors.ingestion_runs"),
        _entry(database="legacy", table="notes", **{"class": "blocker"}, issue=1),
    ),
)

MARIA_TABLES = [
    _table("analytics.seaql_migrations", "BASE TABLE", version="varchar(255) NOT NULL"),
    _table("analytics.metric_sources", "BASE TABLE", id="binary(16) NOT NULL", tenant_id="binary(16) NULL"),
    _table("analytics.metric_definitions", "BASE TABLE", id="binary(16) NOT NULL", tenant_id="binary(16) NULL"),
    _table("analytics.metric_source_measures", "BASE TABLE", id="binary(16) NOT NULL", source_id="binary(16) NOT NULL"),
    _table(
        "analytics.metric_definition_inputs",
        "BASE TABLE",
        definition_id="binary(16) NOT NULL",
        measure_id="binary(16) NOT NULL",
    ),
    _table("connectors.ingestion_runs", "BASE TABLE", id="bigint(20) NOT NULL", tenant="varchar(64) NOT NULL"),
    _table("connectors.ingestion_stage_attempts", "BASE TABLE", run_id="bigint(20) NOT NULL"),
    _table("connectors.schedule_view", "VIEW", run_id="bigint(20) NOT NULL"),
    _table("identity.persons", "BASE TABLE", insight_tenant_id="binary(16) NOT NULL"),
    _table("insight_v3.dashboards", "BASE TABLE", id="char(36) NOT NULL", insight_tenant_id="binary(16) NOT NULL"),
    _table("legacy.notes", "BASE TABLE", id="char(36) NOT NULL"),
]

MARIA_KEYS = [
    ForeignKey("analytics.metric_source_measures", ("source_id",), "analytics.metric_sources", ("id",)),
    ForeignKey("analytics.metric_definition_inputs", ("definition_id",), "analytics.metric_definitions", ("id",)),
    ForeignKey("analytics.metric_definition_inputs", ("measure_id",), "analytics.metric_source_measures", ("id",)),
    ForeignKey("connectors.ingestion_stage_attempts", ("run_id",), "connectors.ingestion_runs", ("id",)),
]


def _deletes(steps: list[Step]) -> list[str]:
    return [step.relation for step in steps if step.action is Action.DELETE]


def test_a_mariadb_row_is_deleted_before_every_row_it_references() -> None:
    steps = mariadb_steps(MARIA_STORE, MARIA_TABLES, MARIA_KEYS, TENANT_A)
    order = _deletes(steps)

    for key in MARIA_KEYS:
        assert order.index(key.table) < order.index(key.parent), f"{key.table} must go before {key.parent}"


def test_mariadb_plans_every_tenant_and_child_table_and_skips_views_and_install_tables() -> None:
    steps = mariadb_steps(MARIA_STORE, MARIA_TABLES, MARIA_KEYS, TENANT_A)

    assert sorted(_deletes(steps)) == [
        "analytics.metric_definition_inputs",
        "analytics.metric_definitions",
        "analytics.metric_source_measures",
        "analytics.metric_sources",
        "connectors.ingestion_runs",
        "connectors.ingestion_stage_attempts",
        "identity.persons",
        "insight_v3.dashboards",
    ]
    assert [step.relation for step in steps if step.action is Action.BLOCKER] == ["legacy.notes"]


def test_a_child_row_follows_the_tenant_of_its_parent() -> None:
    steps = {step.relation: step for step in mariadb_steps(MARIA_STORE, MARIA_TABLES, MARIA_KEYS, TENANT_A)}

    assert steps["connectors.ingestion_stage_attempts"].where == (
        f"(`run_id`) IN (SELECT `id` FROM `connectors`.`ingestion_runs` WHERE LOWER(`tenant`) = '{TENANT_A}')"
    )
    assert TENANT_A.hex in steps["analytics.metric_definition_inputs"].where


def test_a_child_without_a_key_to_its_parent_stops_the_delete() -> None:
    keys = [key for key in MARIA_KEYS if key.table != "connectors.ingestion_stage_attempts"]

    with pytest.raises(PlanError, match="ingestion_stage_attempts"):
        mariadb_steps(MARIA_STORE, MARIA_TABLES, keys, TENANT_A)


def test_the_report_names_blocker_rows_it_keeps_and_no_empty_blocker() -> None:
    held = Step(Server.MARIADB, "legacy.notes", Action.BLOCKER, "1", 1)
    empty = Step(Server.CLICKHOUSE, "presentation.p", Action.BLOCKER, "1", 4390)

    found = report([Line(held, 3), Line(empty, 0)], applied=True)

    assert "Kept:" in found and "legacy.notes: 3 rows (#1)" in found
    assert "presentation.p" not in found
    assert "mariadb: 0 relations checked, 0 rows deleted" in found


def test_the_report_lists_relations_with_rows_and_totals_per_server() -> None:
    lines = [
        Line(Step(Server.CLICKHOUSE, "silver.class_a", Action.DELETE, "x"), 5),
        Line(Step(Server.CLICKHOUSE, "silver.class_b", Action.DELETE, "x"), 0),
        Line(Step(Server.MARIADB, "identity.persons", Action.DELETE, "x"), 2),
    ]

    dry = report(lines, applied=False)
    done = report(lines, applied=True)

    assert "silver.class_a" in dry and "silver.class_b" not in dry
    assert "clickhouse: 2 relations checked, 5 rows to delete" in dry
    assert "mariadb: 1 relations checked, 2 rows to delete" in dry
    assert "Dry run" in dry
    assert "5 rows deleted" in done and "Dry run" not in done


def _relation_for(entry: Entry) -> Table:
    database = entry.database.replace("*", "x")
    table = entry.table.replace("*", "x")
    columns = {"id": "String"}
    if entry.column is not None:
        columns[entry.column] = entry.types[0]
    return _table(f"{database}.{table}", "MergeTree", **columns)


def test_every_clickhouse_tenant_entry_of_the_catalogue_gets_a_delete() -> None:
    store = load().clickhouse
    tenant_entries = [entry for entry in store.exceptions if entry.store in (StoreClass.TENANT, StoreClass.BUILTIN)]

    for entry in tenant_entries:
        steps = clickhouse_steps(store, [_relation_for(entry)], TENANT_A)
        assert [step.action for step in steps] == [Action.DELETE], f"no delete for {entry.name}"

    for column_type in store.standard.types:
        steps = clickhouse_steps(store, [_table("silver.any", "MergeTree", insight_tenant_id=column_type)], TENANT_A)
        assert [step.action for step in steps] == [Action.DELETE], f"no delete for standard {column_type}"


def test_every_mariadb_tenant_and_child_entry_of_the_catalogue_gets_a_delete() -> None:
    store = load().mariadb
    entries = [
        entry
        for entry in store.exceptions
        if entry.exact and entry.store in (StoreClass.TENANT, StoreClass.BUILTIN, StoreClass.CHILD)
    ]
    tables: dict[str, Table] = {}
    keys: list[ForeignKey] = []
    for entry in entries:
        columns = {"id": "binary(16) NOT NULL"}
        if entry.column is not None:
            columns[entry.column] = entry.types[0]
        if entry.parent is not None:
            columns["parent_id"] = "binary(16) NOT NULL"
            keys.append(ForeignKey(entry.name, ("parent_id",), entry.parent, ("id",)))
        tables[entry.name] = _table(entry.name, "VIEW" if entry.note == "A view." else "BASE TABLE", **columns)
    for parent in {entry.parent for entry in entries if entry.parent is not None} - tables.keys():
        columns = {"id": "binary(16) NOT NULL", store.standard.column: store.standard.types[0]}
        tables[parent] = _table(parent, "BASE TABLE", **columns)

    planned = _deletes(mariadb_steps(store, tables.values(), keys, TENANT_A))

    expected = sorted(name for name, table in tables.items() if table.kind == "BASE TABLE")
    assert sorted(planned) == expected


@pytest.mark.parametrize("engine", ["MergeTree", "ReplicatedMergeTree"])
def test_a_v3_dataset_table_gets_a_delete_by_its_tenant_column(engine: str) -> None:
    dataset = _table(
        "insight_datasets.ds_orders",
        engine,
        insight_tenant_id="UUID",
        id="UUID",
        table_name="String",
        raw_data="String",
        received_at="DateTime64(3, 'UTC')",
    )

    steps = clickhouse_steps(load().clickhouse, [dataset], TENANT_A)

    assert [(step.action, step.where) for step in steps] == [
        (Action.DELETE, f"`insight_tenant_id` = toUUID('{TENANT_A}')")
    ]


def test_a_v3_dataset_table_without_the_tenant_column_stops_the_delete() -> None:
    legacy = _table("insight_datasets.ds_orders", "MergeTree", id="UUID", table_name="String", raw_data="String")

    with pytest.raises(PlanError, match="insight_datasets.ds_orders"):
        clickhouse_steps(load().clickhouse, [legacy], TENANT_A)


REGISTRY_COLUMNS = {"insight_tenant_id": "binary(16) NOT NULL", "body": "longtext NOT NULL"}


@pytest.mark.parametrize(
    ("table", "found"),
    [
        pytest.param(
            _table("insight_v3.datasets", "BASE TABLE", physical_table="varchar(128) NULL", **REGISTRY_COLUMNS),
            True,
            id="registry",
        ),
        pytest.param(
            _table("v3_renamed.datasets", "BASE TABLE", physical_table="varchar(128) NULL", **REGISTRY_COLUMNS),
            True,
            id="renamed-database",
        ),
        pytest.param(
            _table("insight_v3.datasets", "VIEW", physical_table="varchar(128) NULL", **REGISTRY_COLUMNS),
            False,
            id="view",
        ),
        pytest.param(_table("insight_v3.datasets", "BASE TABLE", **REGISTRY_COLUMNS), False, id="no-physical-table"),
        pytest.param(
            _table("insight_v3.metrics", "BASE TABLE", physical_table="varchar(128) NULL", **REGISTRY_COLUMNS),
            False,
            id="other-table",
        ),
    ],
)
def test_the_dataset_registry_is_found_by_its_shape(table: Table, found: bool) -> None:
    assert (dataset_registries(MARIA_STORE, [table]) == [table]) is found


def test_the_dataset_tables_of_the_tenant_are_read_by_its_tenant_column() -> None:
    registry = _table("insight_v3.datasets", "BASE TABLE", physical_table="varchar(128) NULL", **REGISTRY_COLUMNS)

    assert dataset_tables_query(MARIA_STORE, registry, TENANT_A) == (
        "SELECT `physical_table` FROM `insight_v3`.`datasets` "
        f"WHERE `insight_tenant_id` = UNHEX('{TENANT_A.hex}') AND `physical_table` IS NOT NULL"
    )


def test_only_the_dataset_tables_of_the_tenant_are_removed() -> None:
    mine = Step(Server.CLICKHOUSE, "insight_datasets.ds_orders_1", Action.DELETE, "c")
    other = Step(Server.CLICKHOUSE, "insight_datasets.ds_orders_2", Action.DELETE, "c")
    same_name = Step(Server.CLICKHOUSE, "presentation.ds_orders_1", Action.DELETE, "c")

    found = removing_owned_tables([mine, other, same_name], ["ds_orders_1"])

    assert [step.action for step in found] == [Action.REMOVE, Action.DELETE, Action.DELETE]


@pytest.mark.parametrize("applied", [False, True], ids=["dry-run", "applied"])
def test_the_report_lists_every_dataset_table_it_drops_also_an_empty_one(applied: bool) -> None:
    empty = Step(Server.CLICKHOUSE, "insight_datasets.ds_orders_1", Action.REMOVE, "c")

    found = report([Line(empty, 0)], applied=applied)

    assert "insight_datasets.ds_orders_1  remove  0" in found, found
