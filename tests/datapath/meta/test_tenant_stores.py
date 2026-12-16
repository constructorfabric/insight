"""Every ClickHouse and MariaDB relation has the standard tenant column or a catalogue entry.

A tenant delete or export finds the rows of one tenant by the standard column, and by
the catalogue for every other relation. A relation with neither keeps the rows of the
tenant after the delete, so the live rules below fail on it.
"""

from __future__ import annotations

import uuid
from collections.abc import Callable, Iterator

import pytest
from insight_datapath import clickhouse as ch
from insight_datapath import mariadb
from insight_datapath import tenant_stores as ts
from insight_datapath.dbt_runner import DbtRunner
from insight_datapath.instance import InstanceConfig
from pydantic import ValidationError

PROBE_TABLE = "tenant_guard_probe"


@pytest.fixture(scope="module")
def catalogue() -> ts.Catalogue:
    return ts.load()


def _entry(**fields: object) -> ts.Entry:
    return ts.Entry.model_validate(fields)


STANDARD = ts.Standard(column="insight_tenant_id", types=("String", "UUID"))
INSTALL_EXACT = _entry(database="silver", table="contract_version", **{"class": "install"})
OTHER_NAME_EXACT = _entry(
    database="usage", table="events", **{"class": "tenant"}, column="tenant_id", types=["UUID"]
)
NULLABLE_GLOB = _entry(
    database="bronze_*",
    table="*",
    **{"class": "tenant"},
    column="insight_tenant_id",
    types=["Nullable(String)"],
)
BLOCKER_GLOB = _entry(database="datasets", table="*", **{"class": "blocker"}, issue=1)
TRANSIENT_GLOB = _entry(database="audit", table="*", **{"class": "transient"})


def _store(*entries: ts.Entry) -> ts.Store:
    return ts.Store(standard=STANDARD, exceptions=entries)


def test_the_catalogue_loads(catalogue: ts.Catalogue) -> None:
    assert catalogue.clickhouse.exceptions
    assert catalogue.mariadb.exceptions


@pytest.mark.parametrize("store", ["clickhouse", "mariadb"])
def test_no_entry_is_hidden_behind_an_earlier_pattern(catalogue: ts.Catalogue, store: str) -> None:
    """The first match wins, so an exact entry after a pattern that covers it never applies."""
    entries: tuple[ts.Entry, ...] = getattr(catalogue, store).exceptions
    shadowed = [
        f"{entry.name} after {earlier.name}"
        for index, entry in enumerate(entries)
        for earlier in entries[:index]
        if entry.exact and earlier.matches(entry.database, entry.table)
    ]

    assert not shadowed, f"entries never reached: {shadowed}"


@pytest.mark.parametrize(
    "fields",
    [
        pytest.param({"class": "tenant"}, id="tenant-without-column"),
        pytest.param(
            {"class": "install", "column": "tenant_id", "types": ["UUID"]}, id="install-with-column"
        ),
        pytest.param({"class": "child"}, id="child-without-parent"),
        pytest.param({"class": "blocker"}, id="blocker-without-issue"),
        pytest.param(
            {"class": "tenant", "column": "x", "types": ["String"], "colour": "red"},
            id="unknown-key",
        ),
    ],
)
def test_an_entry_that_does_not_fit_its_class_is_refused(fields: dict[str, object]) -> None:
    with pytest.raises(ValidationError):
        _entry(database="d", table="t", **fields)


@pytest.mark.parametrize(
    ("relation", "expected"),
    [
        (ts.Relation("silver", "class_a", {"insight_tenant_id": "String"}), []),
        (ts.Relation("gold", "a", {"insight_tenant_id": "UUID"}), []),
        (
            ts.Relation("silver", "class_b", {"id": "String"}),
            ["silver.class_b: no insight_tenant_id and no catalogue entry"],
        ),
        (
            ts.Relation("silver", "class_c", {"insight_tenant_id": "Nullable(String)"}),
            [
                "silver.class_c: insight_tenant_id is Nullable(String), "
                "not ['String', 'UUID'], and no catalogue entry"
            ],
        ),
        (ts.Relation("silver", "contract_version", {"version": "UInt32"}), []),
        (
            ts.Relation("silver", "contract_version", {"tenant_id": "UUID"}),
            ["silver.contract_version: catalogued as install, but has tenant column ['tenant_id']"],
        ),
        (
            ts.Relation("silver", "contract_version", {"insight_tenant_id": "String"}),
            ["silver.contract_version: has the standard tenant column, delete its catalogue entry"],
        ),
        (ts.Relation("usage", "events", {"tenant_id": "UUID"}), []),
        (
            ts.Relation("usage", "events", {"tenant_id": "String"}),
            ["usage.events: tenant_id is String, catalogue allows ['UUID']"],
        ),
        (
            ts.Relation("usage", "events", {"insight_tenant_id": "UUID"}),
            ["usage.events: has the standard tenant column, delete its catalogue entry"],
        ),
        (ts.Relation("bronze_x", "s", {"insight_tenant_id": "Nullable(String)"}), []),
        (
            ts.Relation("bronze_x", "s", {"id": "String"}),
            ["bronze_x.s: catalogued as tenant by insight_tenant_id, no such column"],
        ),
        (ts.Relation("datasets", "d1", {"id": "String"}), []),
        (
            ts.Relation("datasets", "d2", {"insight_tenant_id": "String"}),
            ["datasets.d2: catalogued as blocker, but has tenant column ['insight_tenant_id']"],
        ),
        (ts.Relation("audit", "t1", {"id": "String"}), []),
        (ts.Relation("audit", "t2", {"insight_tenant_id": "String"}), []),
    ],
    ids=lambda value: value.name if isinstance(value, ts.Relation) else "",
)
def test_the_guard_judges_each_relation_by_the_standard_column_or_its_entry(
    relation: ts.Relation, expected: list[str]
) -> None:
    store = _store(INSTALL_EXACT, OTHER_NAME_EXACT, NULLABLE_GLOB, BLOCKER_GLOB, TRANSIENT_GLOB)

    found = ts.violations(store, [relation], databases=[])

    assert found == expected, f"for {relation.name}"


def test_an_exact_entry_with_no_relation_is_stale_only_where_its_database_exists() -> None:
    assert ts.violations(_store(INSTALL_EXACT), [], ["silver"]) == [
        "silver.contract_version: catalogued, but the server has no such relation"
    ]
    assert ts.violations(_store(INSTALL_EXACT), [], []) == []


# Live rules: the stand after every migration and a dbt build of every model.


@pytest.fixture(scope="module")
def built(dbt_runner: DbtRunner) -> None:
    """Every dbt model exists only after a build, so the rules wait for one."""


def test_every_clickhouse_relation_has_the_standard_tenant_column_or_an_entry(
    instance_cfg: InstanceConfig, catalogue: ts.Catalogue, built: None
) -> None:
    found = ts.violations(
        catalogue.clickhouse,
        ts.clickhouse_relations(instance_cfg),
        ts.clickhouse_databases(instance_cfg),
    )

    assert not found, "\n".join(found)


def test_every_mariadb_relation_has_the_standard_tenant_column_or_an_entry(
    instance_cfg: InstanceConfig, catalogue: ts.Catalogue, built: None
) -> None:
    found = ts.violations(
        catalogue.mariadb, ts.mariadb_relations(instance_cfg), ts.mariadb_databases(instance_cfg)
    )

    assert not found, "\n".join(found)


@pytest.fixture
def probe_name() -> str:
    return f"{PROBE_TABLE}_{uuid.uuid4().hex[:8]}"


@pytest.fixture
def clickhouse_probe(instance_cfg: InstanceConfig, probe_name: str) -> Iterator[str]:
    database = instance_cfg.ch_database
    ch.execute(
        instance_cfg, f"CREATE TABLE `{database}`.`{probe_name}` (id UInt64) ENGINE = Memory"
    )
    yield f"{database}.{probe_name}"
    ch.execute(instance_cfg, f"DROP TABLE IF EXISTS `{database}`.`{probe_name}`")


@pytest.fixture
def mariadb_probe(instance_cfg: InstanceConfig, probe_name: str) -> Iterator[str]:
    database = instance_cfg.mariadb_database
    mariadb.query(instance_cfg, f"CREATE TABLE `{database}`.`{probe_name}` (id BIGINT PRIMARY KEY)")
    yield f"{database}.{probe_name}"
    mariadb.query(instance_cfg, f"DROP TABLE IF EXISTS `{database}`.`{probe_name}`")


def _probe_violations(
    store: ts.Store,
    relations: Callable[[InstanceConfig], list[ts.Relation]],
    databases: Callable[[InstanceConfig], list[str]],
    cfg: InstanceConfig,
    probe: str,
) -> list[str]:
    found = ts.violations(store, relations(cfg), databases(cfg))
    return [problem for problem in found if problem.startswith(f"{probe}:")]


def test_a_new_clickhouse_table_with_no_tenant_column_fails_the_guard(
    instance_cfg: InstanceConfig, catalogue: ts.Catalogue, clickhouse_probe: str
) -> None:
    found = _probe_violations(
        catalogue.clickhouse,
        ts.clickhouse_relations,
        ts.clickhouse_databases,
        instance_cfg,
        clickhouse_probe,
    )

    assert found == [f"{clickhouse_probe}: no insight_tenant_id and no catalogue entry"]


def test_a_new_mariadb_table_with_no_tenant_column_fails_the_guard(
    instance_cfg: InstanceConfig, catalogue: ts.Catalogue, mariadb_probe: str
) -> None:
    found = _probe_violations(
        catalogue.mariadb,
        ts.mariadb_relations,
        ts.mariadb_databases,
        instance_cfg,
        mariadb_probe,
    )

    assert found == [f"{mariadb_probe}: no insight_tenant_id and no catalogue entry"]
