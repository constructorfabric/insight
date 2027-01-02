from __future__ import annotations

import json

from insight_datapath.dbt_runner import DbtRunner

NO_NODE = "no_node_has_this_name"


def _parsed_models(dbt_runner: DbtRunner) -> int:
    manifest = json.loads((dbt_runner.target_dir / "manifest.json").read_text(encoding="utf-8"))
    return sum(1 for node in manifest["nodes"].values() if node["resource_type"] == "model")


def test_a_build_with_vars_leaves_every_model_to_the_next_build(dbt_runner: DbtRunner) -> None:
    dbt_runner.build(NO_NODE, dbt_vars={"data_quality_as_of": "2026-12-15"})
    assert _parsed_models(dbt_runner) > 0, "the build with vars parsed no model"

    dbt_runner.build(NO_NODE)
    assert _parsed_models(dbt_runner) > 0, "the build after a build with vars parsed no model"
