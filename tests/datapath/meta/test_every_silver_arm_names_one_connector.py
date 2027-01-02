"""Every arm of a silver union names the one connector whose rows it holds.

`union_by_tag` leaves out the rows of a removed connector instance. It takes the
connector from the arm's tags. An arm without a connector tag, or with the tag of
an unrelated connector, keeps the removed data or loses the data of an instance
that still runs, and no build fails.
"""

from __future__ import annotations

import re
from typing import TYPE_CHECKING, Any

import pytest
import yaml
from insight_datapath.dbt_parse import REPO_ROOT, parse_project

if TYPE_CHECKING:
    from collections.abc import Mapping

CONNECTORS_DIR = REPO_ROOT / "src/ingestion/connectors"

#: It gives the rows of every Cursor instance one constant source id, so no removal matches them.
WITHOUT_AN_INSTANCE = frozenset({"seed_identity_inputs_from_cursor"})

#: It counts the copies of an analysis. A Silver model that reads it takes no row from it.
ATTEMPTS = "model.ingestion.sonarqube__attempts"

FILTERS = ("union_by_tag(", "without_removed_instances(")

WATERMARK = re.compile(r"silver_incremental_watermark\(\[([^]]*)\]")
#: `unique_key` is a boundary for each row, so no other row can hide it.
NAMES_THE_CONNECTOR = frozenset({"source", "data_source", "insight_source_type", "unique_key"})

HISTORY_READ = re.compile(r"(without_removed_data_sources\()?ref\('(\w+)'\)")

Tags = frozenset[str]


def _main_connectors() -> dict[str, str]:
    """Each connector with the connector whose Secret it uses: itself, unless it is bundled."""
    mains: dict[str, str] = {}
    for path in sorted(CONNECTORS_DIR.glob("*/*/descriptor.yaml")):
        descriptor = yaml.safe_load(path.read_text(encoding="utf-8"))
        name = descriptor["name"]
        mains[name] = (descriptor.get("secret") or {}).get("from_connector") or name
    return mains


def _misnamed(arms: Mapping[str, Tags], mains: Mapping[str, str]) -> dict[str, list[str]]:
    """The arms whose connector tags do not name exactly one instance.

    A main connector and its bundled connectors share one instance: one Secret gives
    them one source id, and reconcile removes them together.
    """
    named = {name: sorted(tags & mains.keys()) for name, tags in arms.items()}
    return {name: tags for name, tags in named.items() if len({mains[tag] for tag in tags}) != 1}


@pytest.fixture(scope="module")
def models(tmp_path_factory: pytest.TempPathFactory) -> dict[str, dict[str, Any]]:
    nodes = parse_project(tmp_path_factory.mktemp("arms"))["nodes"]
    return {key: node for key, node in nodes.items() if node["resource_type"] == "model"}


@pytest.fixture(scope="module")
def arms(models: dict[str, dict[str, Any]]) -> dict[str, Tags]:
    return {
        node["name"]: frozenset(node["tags"])
        for node in models.values()
        if any(tag.startswith("silver:") for tag in node["tags"])
    }


def test_every_silver_arm_names_one_connector(arms: dict[str, Tags]) -> None:
    assert len(arms) > 100, f"only {len(arms)} arms parsed"

    misnamed = _misnamed(arms, _main_connectors())

    assert misnamed.keys() == WITHOUT_AN_INSTANCE, misnamed


def test_every_model_that_reads_staging_leaves_out_the_removed_instances(
    models: dict[str, dict[str, Any]],
) -> None:
    connector_models = {
        key
        for key, node in models.items()
        if node["original_file_path"].startswith("../connectors/")
    }
    readers = [
        node
        for key, node in models.items()
        if key not in connector_models
        and (connector_models - {ATTEMPTS}).intersection(node["depends_on"]["nodes"])
    ]
    assert len(readers) > 50, f"only {len(readers)} readers parsed"

    unfiltered = [
        node["name"] for node in readers if not any(macro in node["raw_code"] for macro in FILTERS)
    ]
    assert unfiltered == []


def test_every_silver_watermark_names_the_connector(models: dict[str, dict[str, Any]]) -> None:
    """Two connectors can use one source id. The newer rows of one then hide the rows of the other."""
    keys = {
        node["name"]: frozenset(re.findall(r"'(\w+)'", watermark))
        for node in models.values()
        if not node["original_file_path"].startswith("../connectors/")
        for watermark in WATERMARK.findall(node["raw_code"])
    }
    assert len(keys) > 40, f"only {len(keys)} watermarks parsed"

    assert [name for name, columns in keys.items() if not columns & NAMES_THE_CONNECTOR] == []


@pytest.fixture(scope="module")
def history(models: dict[str, dict[str, Any]]) -> frozenset[str]:
    """The classes that a rebuild leaves as they are, so they keep the rows of a removed instance."""
    return frozenset(
        node["name"]
        for node in models.values()
        if node["config"].get("full_refresh") is False
        and not node["original_file_path"].startswith("../connectors/")
    )


def test_every_read_of_a_class_that_refuses_a_rebuild_leaves_out_the_removed_instances(
    models: dict[str, dict[str, Any]], history: frozenset[str]
) -> None:
    reads = [
        (node["name"], name, bool(filtered))
        for node in models.values()
        for filtered, name in HISTORY_READ.findall(node["raw_code"])
        if name in history
    ]
    assert {name for _, name, _ in reads} == history

    assert [(reader, name) for reader, name, filtered in reads if not filtered] == []


def test_a_class_that_refuses_a_rebuild_names_the_connector_of_each_row(
    models: dict[str, dict[str, Any]], arms: dict[str, Tags], history: frozenset[str]
) -> None:
    mains = _main_connectors()
    code = {node["name"]: node["raw_code"] for node in models.values()}
    contributors = {
        arm: sorted(tags & mains.keys())
        for arm, tags in arms.items()
        if tags & {f"silver:{name}" for name in history}
    }
    assert contributors

    misnamed = [
        arm
        for arm, connectors in contributors.items()
        if any(
            f"'insight_{connector.replace('-', '_')}' AS data_source" not in code[arm]
            for connector in connectors
        )
    ]
    assert misnamed == []


@pytest.mark.parametrize(
    ("tags", "misnamed"),
    [
        ({"zoom", "silver:class_people"}, False),
        ({"zoom", "zoom-joined", "silver:class_people"}, False),
        ({"zoom", "slack", "silver:class_people"}, True),
        ({"silver", "silver:class_people"}, True),
    ],
)
def test_an_arm_with_the_tags_of_two_instances_or_none_is_misnamed(
    tags: set[str], misnamed: bool
) -> None:
    mains = {"zoom": "zoom", "zoom-joined": "zoom", "slack": "slack"}

    assert bool(_misnamed({"arm": frozenset(tags)}, mains)) == misnamed, tags
