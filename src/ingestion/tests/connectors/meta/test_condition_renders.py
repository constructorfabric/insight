"""Every manifest condition renders a bool, whatever the response holds.

CDK 7.27 reads a rendered `None` or a raw field value as true, so
`{{ a and x.get('y') }}` passes when `y` is missing. A fixture rarely covers
that case, so this test renders each `condition`, `predicate` and
`stop_condition` against two synthetic contexts: one where every field is
missing, and one where every field is present with an opaque value.
"""

from __future__ import annotations

from collections.abc import Iterator
from pathlib import Path
from typing import Any

import pytest
import yaml
from airbyte_cdk.sources.declarative.interpolation.jinja import JinjaInterpolation

_CONNECTORS = Path(__file__).resolve().parents[3] / "connectors"
_CONDITION_KEYS = frozenset({"condition", "predicate", "stop_condition"})
_RUNTIME_DEFAULT = "False"
_MAPPING_VARIABLES = (
    "config",
    "response",
    "record",
    "last_record",
    "headers",
    "stream_slice",
    "stream_state",
    "next_page_token",
    "last_page_token_value",
)

_ALLOWED_NON_BOOL = {
    ("allure", "{{ response.get('last', true) }}"): (
        "`last` is a JSON bool; a missing value stops the walk, the safe direction"
    ),
    ("jira", "{{ response.get('lastPage', true) }}"): (
        "`lastPage` is a JSON bool; a missing value stops the walk, the safe direction"
    ),
    ("bitbucket-cloud", "record['slug'] | regex_search"): ("`slug` is a required string of the repository object"),
    ("gitlab", "record['path_with_namespace'] | regex_search"): (
        "`path_with_namespace` is a required string of the project object"
    ),
}


class _Present:
    """A field value that exists, is truthy and matches any comparison."""

    def get(self, *_: object) -> _Present:
        return _Present()

    def __getitem__(self, _: object) -> _Present:
        return _Present()

    def __getattr__(self, name: str) -> _Present:
        if name.startswith("__"):
            raise AttributeError(name)
        return _Present()

    def __bool__(self) -> bool:
        return True

    def __eq__(self, _: object) -> bool:
        return True

    def __ne__(self, _: object) -> bool:
        return False

    def __lt__(self, _: object) -> bool:
        return True

    __le__ = __gt__ = __ge__ = __lt__

    def __hash__(self) -> int:
        return 0

    def __len__(self) -> int:
        return 1

    def __iter__(self) -> Iterator[_Present]:
        return iter([_Present()])

    def __str__(self) -> str:
        return "<present>"


def _contexts() -> dict[str, dict[str, Any]]:
    missing: dict[str, Any] = {name: {} for name in _MAPPING_VARIABLES}
    missing["last_page_size"] = 0

    present: dict[str, Any] = {name: _Present() for name in _MAPPING_VARIABLES}
    present["last_page_size"] = _Present()

    return {"every field missing": missing, "every field present": present}


def _conditions(node: object) -> Iterator[str]:
    if isinstance(node, dict):
        for key, value in node.items():
            if key in _CONDITION_KEYS and isinstance(value, str) and "{{" in value:
                yield value
            yield from _conditions(value)
    elif isinstance(node, list):
        for item in node:
            yield from _conditions(item)


def _render(expression: str, context: dict[str, Any]) -> object:
    variables = dict(context)
    config = variables.pop("config")
    try:
        return JinjaInterpolation().eval(expression, config, _RUNTIME_DEFAULT, parameters={}, **variables)
    except Exception as error:  # noqa: BLE001 - a raised render fails the sync loudly, not silently
        return error


def non_bool_renders(expression: str) -> list[str]:
    """Names each synthetic context in which `expression` renders no bool."""
    violations = []
    for name, context in _contexts().items():
        rendered = _render(expression, context)
        if isinstance(rendered, (Exception, bool)):
            continue
        violations.append(f"{name}: rendered {rendered!r}")
    return violations


def _allowance(connector: str, expression: str) -> tuple[str, str] | None:
    for key in _ALLOWED_NON_BOOL:
        allowed_connector, fragment = key
        if allowed_connector == connector and fragment in expression:
            return key
    return None


def _manifests() -> dict[str, Path]:
    return {
        manifest.parent.name: manifest
        for manifest in sorted(_CONNECTORS.glob("*/*/connector.yaml"))
        if not (manifest.parent / "pyproject.toml").is_file()
    }


@pytest.mark.parametrize("connector", sorted(_manifests()))
def test_every_condition_of_the_manifest_renders_a_bool(connector: str) -> None:
    manifest = yaml.safe_load(_manifests()[connector].read_text())

    violations = []
    for expression in _conditions(manifest):
        if _allowance(connector, expression):
            continue
        violations.extend(f"{expression!r} -> {v}" for v in non_bool_renders(expression))

    assert not violations, (
        "these conditions must render True or False; write "
        "`x.get('y') not in (none, '')` instead of a raw `x.get('y')`:\n" + "\n".join(violations)
    )


def test_every_allowance_still_matches_a_condition() -> None:
    used = set()
    for connector, path in _manifests().items():
        for expression in _conditions(yaml.safe_load(path.read_text())):
            key = _allowance(connector, expression)
            if key:
                used.add(key)

    assert used == set(_ALLOWED_NON_BOOL), f"stale allowances: {set(_ALLOWED_NON_BOOL) - used}"


@pytest.mark.parametrize(
    "expression",
    [
        "{{ response.get('next_cursor') and not response.get('query_id') }}",
        "{{ record.get('type') == 'Issue' and record.get('idReadable') }}",
        "{{ response.get('last') }}",
    ],
)
def test_a_condition_that_leaks_a_field_value_is_caught(expression: str) -> None:
    assert non_bool_renders(expression), f"should be caught: {expression!r}"


@pytest.mark.parametrize(
    "expression",
    [
        "{{ response.get('next_cursor') not in (none, '') and not response.get('query_id') }}",
        "{{ not response.get('next_cursor') or last_page_size < 100 }}",
        "{{ (record.get('users') or []) | length > 0 }}",
    ],
)
def test_a_condition_that_renders_a_bool_passes(expression: str) -> None:
    assert not non_bool_renders(expression), f"should pass: {expression!r}"
