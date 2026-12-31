"""The CDK gives a form rule the same result as the connectors service, whatever `$schema` the spec has.

`testdata/form-rules.json` holds synthetic rules and configs. The Rust tests of the
connectors service read the same file.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest
from airbyte_cdk.models import ConnectorSpecification
from airbyte_cdk.sources.utils.schema_helpers import check_config_against_spec_or_exit
from airbyte_cdk.utils.traced_exception import AirbyteTracedException

_RULES = json.loads((Path(__file__).parent / "testdata" / "form-rules.json").read_text(encoding="utf-8"))
_CASES = [pytest.param(rule, case["config"], case["met"], id=case["case"]) for rule in _RULES for case in rule["cases"]]


# INVARIANT: the CDK reads a spec with no `$schema`, or with one it does not know, as draft 2020-12.
_DIALECTS = [
    pytest.param({"$schema": "http://json-schema.org/draft-07/schema#"}, id="draft-07"),
    pytest.param({"$schema": "http://json-schema.org/schema#"}, id="no draft in the address"),
    pytest.param({}, id="no $schema"),
]


def _accepts(spec: ConnectorSpecification, config: dict[str, Any]) -> bool:
    try:
        check_config_against_spec_or_exit(config, spec)
    except AirbyteTracedException:
        return False
    return True


@pytest.mark.parametrize("dialect", _DIALECTS)
@pytest.mark.parametrize(("rule", "config", "met"), _CASES)
def test_the_cdk_accepts_a_config_only_when_it_meets_the_rule(
    dialect: dict[str, str], rule: dict[str, Any], config: dict[str, Any], met: bool
) -> None:
    entry = {"description": rule["message"], "form_field": rule["field"], **rule["schema"]}
    spec = ConnectorSpecification(connectionSpecification={**dialect, "type": "object", "allOf": [entry]})

    assert _accepts(spec, config) is met
