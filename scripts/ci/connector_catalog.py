#!/usr/bin/env python3
"""Connector catalog generator: the list of predefined connectors for the portal.

The generator reads every `descriptor.yaml` under `src/ingestion/connectors` and the
config spec of each connector: `connector.yaml` for a nocode connector, and
`source_*/spec.json` for a CDK connector. It writes
`src/backend/services/connectors/connector-catalog.json`. The connectors service embeds
that file and serves it at `GET /v1/connector-catalog`.

Rules:
  - The catalog does not show the fields that reconcile injects: `insight_tenant_id`,
    `insight_source_id`, and the git-proxy fields of a descriptor with
    `platform_config.git_proxy`. It also does not show the `operator_fields` of the
    descriptor.
  - A field that names a network address has `network: url` or `network: host`. The
    descriptor lists these fields in `egress_fields`. The generator fails when a field
    key ends in `_url`, `_host` or `_server`, or has `format: uri`, and the descriptor
    does not list it.
  - `ui_supported` is false, and `fields` is empty, when the spec uses a feature that a
    flat form cannot show, or when the descriptor has `settings.fields`. A keyword that
    the generator does not map and that is not in `DOCUMENTATION_KEYWORDS` is such a
    feature.
  - A connector with `secret.from_connector: X` is a bundled connector of X. It has no
    entry of its own. The entry of X lists it in `bundled_connectors`.

Usage: python3 scripts/ci/connector_catalog.py [--check] [--repo-root DIR]
Exit:  0 when the catalog is written or current, 1 on an invalid connector or a stale file.
"""

from __future__ import annotations

import argparse
import dataclasses
import json
import sys
from itertools import zip_longest
from pathlib import Path
from typing import TYPE_CHECKING, Annotated, Literal

import yaml
from pydantic import BaseModel, BeforeValidator, ConfigDict, Field, JsonValue, ValidationError

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable, Mapping

CONNECTORS_DIR = Path("src/ingestion/connectors")
CATALOG_PATH = Path("src/backend/services/connectors/connector-catalog.json")
REGENERATE = "python3 scripts/ci/connector_catalog.py"

PLATFORM_FIELDS = frozenset({"insight_tenant_id", "insight_source_id"})
GIT_PROXY_FIELDS = frozenset({"git_proxy_url", "git_proxy_token"})
NETWORK_KEY_SUFFIXES = ("_url", "_host", "_server")
FIELD_TYPES = frozenset({"string", "integer", "boolean", "array"})
ITEM_TYPES = frozenset({"string", "integer"})
# Keywords that a flat form can drop: they describe a value, but do not change the form.
DOCUMENTATION_KEYWORDS = frozenset(
    {
        "$schema",
        "title",
        "description",
        "examples",
        "order",
        "type",
        "properties",
        "required",
        "additionalProperties",
        "minLength",
        "maxLength",
        "minimum",
        "maximum",
        "exclusiveMinimum",
        "exclusiveMaximum",
        "minItems",
        "maxItems",
        "uniqueItems",
    }
)

Network = Literal["url", "host"]
JsonType = str | tuple[str, ...] | None


class CatalogError(Exception):
    pass


class _Input(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore", populate_by_name=True)


class _Schema(_Input):
    """A JSON Schema object. It keeps the keywords that it does not declare, so the generator can refuse them."""

    model_config = ConfigDict(frozen=True, extra="allow", populate_by_name=True)

    def unknown_keywords(self) -> list[str]:
        return sorted(set(self.model_extra or {}) - DOCUMENTATION_KEYWORDS)


class _Combinators(_Schema):
    one_of: JsonValue = Field(default=None, alias="oneOf")
    any_of: JsonValue = Field(default=None, alias="anyOf")
    all_of: JsonValue = Field(default=None, alias="allOf")

    def combinator(self) -> str | None:
        used = (("oneOf", self.one_of), ("anyOf", self.any_of), ("allOf", self.all_of))
        return next((name for name, value in used if value is not None), None)


class Items(_Schema):
    type: JsonType = None


class Property(_Combinators):
    type: JsonType = None
    items: Items | None = None
    title: str | None = None
    description: str | None = None
    airbyte_secret: bool = False
    default: JsonValue = None
    order: int | None = None
    format: str | None = None
    pattern: str | None = None


class ConnectionSpec(_Combinators):
    properties: dict[str, Property] = {}
    required: tuple[str, ...] = ()


class NocodeSpec(_Input):
    connection_specification: ConnectionSpec


class NocodeManifest(_Input):
    spec: NocodeSpec


class CdkSpec(_Input):
    connection_specification: ConnectionSpec = Field(alias="connectionSpecification")


def _crons(value: object) -> object:
    return (value,) if isinstance(value, str) else value


class SecretBlock(_Input):
    required_fields: tuple[str, ...] = ()
    from_connector: str | None = None


class SettingsBlock(_Input):
    fields: tuple[str, ...] = ()


class PlatformConfig(_Input):
    git_proxy: bool = False


class Descriptor(_Input):
    name: str
    title: str
    type: Literal["nocode", "cdk"] = "nocode"
    schedule: Annotated[tuple[str, ...], BeforeValidator(_crons)]
    secret: SecretBlock = SecretBlock()
    settings: SettingsBlock = SettingsBlock()
    platform_config: PlatformConfig = PlatformConfig()
    egress_fields: dict[str, Network] = {}
    operator_fields: tuple[str, ...] = ()


@dataclasses.dataclass(frozen=True)
class Connector:
    descriptor: Descriptor
    spec: ConnectionSpec
    area: str
    readme: str | None


@dataclasses.dataclass(frozen=True)
class CatalogField:
    key: str
    title: str | None
    description: str | None
    type: str
    items: str | None
    required: bool
    secret: bool
    default: JsonValue
    order: int | None
    format: str | None
    pattern: str | None
    network: Network | None


@dataclasses.dataclass(frozen=True)
class CatalogEntry:
    name: str
    title: str
    area: str
    readme: str | None
    schedule: tuple[str, ...]
    ui_supported: bool
    bundled_connectors: tuple[str, ...]
    fields: tuple[CatalogField, ...]


def _parsed[M: BaseModel](path: Path, parse: Callable[[], M]) -> M:
    try:
        return parse()
    except ValidationError as error:
        problems = "; ".join(
            f"{'.'.join(map(str, problem['loc']))}: {problem['type']}" for problem in error.errors(include_input=False)
        )
        raise CatalogError(f"{path}: {problems}") from None


def _yaml(path: Path) -> object:
    return yaml.safe_load(path.read_text(encoding="utf-8"))


def _spec(descriptor: Descriptor, directory: Path) -> ConnectionSpec:
    match descriptor.type:
        case "nocode":
            path = directory / "connector.yaml"
            return _parsed(path, lambda: NocodeManifest.model_validate(_yaml(path))).spec.connection_specification
        case "cdk":
            paths = sorted(directory.glob("source_*/spec.json"))
            if len(paths) != 1:
                raise CatalogError(f"{directory}: a CDK connector needs one source_*/spec.json, found {len(paths)}")
            return _parsed(
                paths[0], lambda: CdkSpec.model_validate_json(paths[0].read_bytes())
            ).connection_specification


def load_connector(repo_root: Path, descriptor_path: Path) -> Connector:
    directory = descriptor_path.parent
    descriptor = _parsed(descriptor_path, lambda: Descriptor.model_validate(_yaml(descriptor_path)))
    readme = directory / "README.md"
    return Connector(
        descriptor=descriptor,
        spec=_spec(descriptor, directory),
        area=directory.parent.name,
        readme=readme.relative_to(repo_root).as_posix() if readme.is_file() else None,
    )


def form_properties(connector: Connector) -> dict[str, Property]:
    """The spec properties that an admin fills in: every property that reconcile does not inject."""
    descriptor = connector.descriptor
    injected = PLATFORM_FIELDS | (GIT_PROXY_FIELDS if descriptor.platform_config.git_proxy else frozenset())
    hidden = injected | frozenset(descriptor.operator_fields)
    return {key: field for key, field in connector.spec.properties.items() if key not in hidden}


def _required(connector: Connector) -> frozenset[str]:
    return frozenset(connector.spec.required) | frozenset(connector.descriptor.secret.required_fields)


def _names_a_network_address(key: str, field: Property) -> bool:
    return key.endswith(NETWORK_KEY_SUFFIXES) or field.format == "uri"


def check_connector(connector: Connector) -> None:
    descriptor = connector.descriptor
    form = form_properties(connector)

    unlisted = sorted(
        key
        for key, field in form.items()
        if _names_a_network_address(key, field) and key not in descriptor.egress_fields
    )
    if unlisted:
        raise CatalogError(f"{descriptor.name}: list the network fields {', '.join(unlisted)} in egress_fields")

    unknown = sorted(set(descriptor.egress_fields) - set(form))
    if unknown:
        raise CatalogError(f"{descriptor.name}: egress_fields names {', '.join(unknown)}, which the form does not have")

    absent = sorted(set(descriptor.secret.required_fields) - set(connector.spec.properties))
    if absent:
        raise CatalogError(
            f"{descriptor.name}: secret.required_fields names {', '.join(absent)}, which the spec does not have"
        )

    for key in descriptor.operator_fields:
        if key not in connector.spec.properties:
            raise CatalogError(f"{descriptor.name}: operator_fields names {key}, which the spec does not have")
        if key in _required(connector):
            raise CatalogError(f"{descriptor.name}: operator field {key} is required, so the form cannot omit it")


def _field_problem(field: Property) -> str | None:
    combinator = field.combinator()
    if combinator:
        return f"uses {combinator}"
    unknown = field.unknown_keywords() + (field.items.unknown_keywords() if field.items else [])
    if unknown:
        return f"uses {', '.join(unknown)}"
    if field.type == "object":
        return "is a nested object"
    if field.type not in FIELD_TYPES:
        return f"has type {field.type}"
    if field.type == "array":
        item = field.items.type if field.items else None
        if item not in ITEM_TYPES:
            return f"is an array of {item}"
    return None


def unsupported_reason(connector: Connector) -> str | None:
    """Why a flat form cannot show the connector, or None when it can."""
    if connector.descriptor.settings.fields:
        return "the descriptor has settings.fields"
    combinator = connector.spec.combinator()
    if combinator:
        return f"the spec uses {combinator}"
    unknown = connector.spec.unknown_keywords()
    if unknown:
        return f"the spec uses {', '.join(unknown)}"
    for key, field in form_properties(connector).items():
        problem = _field_problem(field)
        if problem:
            return f"{key} {problem}"
    return None


def _catalog_field(key: str, field: Property, connector: Connector) -> CatalogField:
    return CatalogField(
        key=key,
        title=field.title,
        description=field.description,
        type=str(field.type),
        items=str(field.items.type) if field.type == "array" and field.items else None,
        required=key in _required(connector),
        secret=field.airbyte_secret,
        default=field.default,
        order=field.order,
        format=field.format,
        pattern=field.pattern,
        network=connector.descriptor.egress_fields.get(key),
    )


def _form_fields(connector: Connector) -> tuple[CatalogField, ...]:
    fields = (_catalog_field(key, field, connector) for key, field in form_properties(connector).items())
    return tuple(sorted(fields, key=lambda field: (field.order is None, field.order or 0, field.key)))


def catalog_entry(connector: Connector, bundled: Iterable[str]) -> CatalogEntry:
    descriptor = connector.descriptor
    ui_supported = unsupported_reason(connector) is None
    return CatalogEntry(
        name=descriptor.name,
        title=descriptor.title,
        area=connector.area,
        readme=connector.readme,
        schedule=descriptor.schedule,
        ui_supported=ui_supported,
        bundled_connectors=tuple(sorted(bundled)),
        fields=_form_fields(connector) if ui_supported else (),
    )


def main_connector(bundled: Connector, by_name: Mapping[str, Connector]) -> str:
    """The main connector of `bundled`. Its form must give every field that `bundled` requires."""
    name = bundled.descriptor.name
    main_name = bundled.descriptor.secret.from_connector or ""
    main = by_name.get(main_name)
    if main is None:
        raise CatalogError(f"{name}: secret.from_connector names {main_name}, which has no descriptor")
    if main.descriptor.secret.from_connector:
        raise CatalogError(f"{name}: main connector {main_name} is also a bundled connector")

    missing = sorted(set(bundled.descriptor.secret.required_fields) - set(form_properties(main)))
    if missing:
        raise CatalogError(f"{name}: required fields {', '.join(missing)} are not fields of main connector {main_name}")
    return main_name


def build_catalog(repo_root: Path) -> tuple[CatalogEntry, ...]:
    descriptors = sorted((repo_root / CONNECTORS_DIR).glob("*/*/descriptor.yaml"))
    connectors = [load_connector(repo_root, path) for path in descriptors]
    for connector in connectors:
        check_connector(connector)

    by_name = {connector.descriptor.name: connector for connector in connectors}
    bundles: dict[str, list[str]] = {}
    for connector in connectors:
        if connector.descriptor.secret.from_connector:
            bundles.setdefault(main_connector(connector, by_name), []).append(connector.descriptor.name)

    entries = (
        catalog_entry(connector, bundles.get(connector.descriptor.name, ()))
        for connector in connectors
        if not connector.descriptor.secret.from_connector
    )
    return tuple(sorted(entries, key=lambda entry: entry.name))


def render(entries: Iterable[CatalogEntry]) -> str:
    document = {"connectors": [dataclasses.asdict(entry) for entry in entries]}
    return json.dumps(document, indent=2, sort_keys=True, ensure_ascii=False) + "\n"


def stale_message(committed: str, generated: str) -> str | None:
    if committed == generated:
        return None
    end = "<end of file>"
    lines = zip_longest(committed.splitlines(), generated.splitlines(), fillvalue=end)
    for number, (old, new) in enumerate(lines, start=1):
        if old != new:
            return (
                f"{CATALOG_PATH} is stale at line {number}:\n  committed: {old}\n  generated: {new}\n"
                f"Regenerate: {REGENERATE}"
            )
    return (
        f"{CATALOG_PATH} differs only in line terminators; the canonical form is LF with one trailing newline.\n"
        f"Regenerate: {REGENERATE}"
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Write the connector catalog that the connectors service serves.")
    parser.add_argument("--check", action="store_true", help="fail when the committed catalog is not current")
    parser.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parents[2])
    args = parser.parse_args(argv)

    output = args.repo_root / CATALOG_PATH
    try:
        generated = render(build_catalog(args.repo_root))
        if not args.check:
            output.write_text(generated, encoding="utf-8")
            return 0
        problem = stale_message(output.read_bytes().decode("utf-8"), generated)
    except (CatalogError, OSError, yaml.YAMLError) as error:
        sys.stderr.write(f"connector catalog: {error}\n")
        return 1

    if problem:
        sys.stderr.write(f"{problem}\n")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
