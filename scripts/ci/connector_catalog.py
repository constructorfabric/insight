#!/usr/bin/env python3

from __future__ import annotations

import argparse
import dataclasses
import json
import re
import subprocess
import sys
from itertools import zip_longest
from pathlib import Path
from typing import TYPE_CHECKING, Annotated, Literal

import yaml
from pydantic import BaseModel, BeforeValidator, ConfigDict, Field, JsonValue, ValidationError

sys.path.append(str(Path(__file__).resolve().parents[2] / "src/ingestion/reconcile-connectors/python"))

from compose_source_config import PLATFORM_FIELDS
from connector_rules import rule_problem
from git_proxy_injection import GIT_PROXY_FIELDS

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable, Mapping, Sequence

CONNECTORS_DIR = Path("src/ingestion/connectors")
CATALOG_PATH = Path("src/backend/services/connectors/connector-catalog.json")
REGENERATE = (
    "uv run --python 3.12 --with pydantic --with pyyaml --with jsonschema python scripts/ci/connector_catalog.py"
)

NETWORK_WORDS = frozenset({"url", "uri", "host", "hostname", "server", "endpoint"})
CREDENTIAL_WORDS = frozenset(
    {
        "token",
        "tokens",
        "secret",
        "secrets",
        "password",
        "passwords",
        "passwd",
        "passphrase",
        "key",
        "apikey",
        "apitoken",
        "credential",
        "credentials",
        "cookie",
    }
)
RULE_SENTENCE_MAX_CHARS = 200
KEY_WORD = re.compile(r"[A-Z]+(?![a-z])|[A-Z]?[a-z0-9]+")
OPTIONAL_KEYS = frozenset(
    {"multiline", "minimum", "maximum", "min_length", "max_length", "min_items", "max_items", "rules"}
)
FIELD_TYPES = frozenset({"string", "integer", "boolean", "array"})
ITEM_TYPES = frozenset({"string", "integer"})
# https://html.spec.whatwg.org/multipage/input.html#the-pattern-attribute
BROWSER_PATTERN_CHECK = """
const patterns = JSON.parse(require("fs").readFileSync(0, "utf8"));
new RegExp("", "v");
const compiles = (pattern) => {
  try {
    new RegExp(pattern, "v");
    new RegExp(`^(?:${pattern})$`, "v");
    return true;
  } catch {
    return false;
  }
};
console.log(JSON.stringify(patterns.map(compiles)));
"""
IGNORED_KEYWORDS = frozenset(
    {"$schema", "title", "description", "examples", "order", "type", "properties", "required", "additionalProperties"}
)

Network = Literal["url", "host"]
JsonType = str | tuple[str, ...] | None


class CatalogError(Exception):
    pass


class _Input(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore", populate_by_name=True)


class _Schema(_Input):
    model_config = ConfigDict(frozen=True, extra="allow", populate_by_name=True)

    def unknown_keywords(self) -> list[str]:
        return sorted(set(self.model_extra or {}) - IGNORED_KEYWORDS)


class _Combinators(_Schema):
    one_of: JsonValue = Field(default=None, alias="oneOf")
    any_of: JsonValue = Field(default=None, alias="anyOf")

    def combinator(self) -> str | None:
        used = (("oneOf", self.one_of), ("anyOf", self.any_of))
        return next((name for name, value in used if value is not None), None)


class Items(_Schema):
    type: JsonType = None
    format: str | None = None
    pattern: str | None = None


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
    multiline: bool = False
    minimum: int | None = None
    maximum: int | None = None
    min_length: int | None = Field(default=None, alias="minLength", ge=0)
    max_length: int | None = Field(default=None, alias="maxLength", ge=0)
    min_items: int | None = Field(default=None, alias="minItems", ge=0)
    max_items: int | None = Field(default=None, alias="maxItems", ge=0)


class SpecRule(_Schema):
    __pydantic_extra__: dict[str, JsonValue] = Field(init=False)

    description: str | None = None
    form_field: str | None = None

    def is_for_the_form(self) -> bool:
        return self.description is not None or self.form_field is not None


class ConnectionSpec(_Combinators):
    properties: dict[str, Property] = {}
    required: tuple[str, ...] = ()
    all_of: tuple[SpecRule, ...] = Field(default=(), alias="allOf")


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
    credential_route_fields: tuple[str, ...] = ()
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
    credential_route: bool
    multiline: bool | None
    minimum: int | None
    maximum: int | None
    min_length: int | None
    max_length: int | None
    min_items: int | None
    max_items: int | None


@dataclasses.dataclass(frozen=True)
class BundledConnector:
    name: str
    title: str


@dataclasses.dataclass(frozen=True)
class CatalogRule:
    field: str
    message: str
    schema: dict[str, JsonValue]


@dataclasses.dataclass(frozen=True)
class CatalogEntry:
    name: str
    title: str
    area: str
    readme: str | None
    schedule: tuple[str, ...]
    ui_supported: bool
    bundled_connectors: tuple[BundledConnector, ...]
    fields: tuple[CatalogField, ...]
    rules: tuple[CatalogRule, ...] | None = None


def _parsed[M: BaseModel](path: Path, parse: Callable[[], M]) -> M:
    try:
        return parse()
    except ValidationError as error:
        problems = "; ".join(
            f"{'.'.join(map(str, problem['loc']))}: {problem['type']}" for problem in error.errors(include_input=False)
        )
        raise CatalogError(f"{path}: {problems}") from None


def _yaml(path: Path) -> object:
    try:
        return yaml.safe_load(path.read_text(encoding="utf-8"))
    except yaml.YAMLError as error:
        raise CatalogError(f"{path}: {error}") from None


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
    descriptor = connector.descriptor
    injected = PLATFORM_FIELDS | (GIT_PROXY_FIELDS if descriptor.platform_config.git_proxy else frozenset())
    hidden = injected | frozenset(descriptor.operator_fields)
    return {key: field for key, field in connector.spec.properties.items() if key not in hidden}


def _required(connector: Connector) -> frozenset[str]:
    return frozenset(connector.spec.required) | frozenset(connector.descriptor.secret.required_fields)


def _key_words(key: str) -> frozenset[str]:
    return frozenset(word.lower() for word in KEY_WORD.findall(key))


def _names_a_network_address(key: str, field: Property) -> bool:
    formats = (field.format, field.items.format if field.items else None)
    return not NETWORK_WORDS.isdisjoint(_key_words(key)) or "uri" in formats


def _names_a_credential(key: str) -> bool:
    return not CREDENTIAL_WORDS.isdisjoint(_key_words(key))


def _check_words(name: str, field: Property) -> None:
    if field.multiline and field.type in ("integer", "number", "boolean"):
        raise CatalogError(f"{name}: delete multiline, only a text or a list can have it")
    if field.multiline and field.airbyte_secret:
        raise CatalogError(f"{name}: delete multiline, the form cannot hide a secret in a box with many lines")
    if field.type == "array":
        for word, value in (("format", field.format), ("pattern", field.pattern)):
            if value is not None:
                raise CatalogError(f"{name}: move {word} from the list to its items")


def _catalog_rule(name: str, rule: SpecRule, connector: Connector) -> CatalogRule:
    form = form_properties(connector)
    if not rule.description or not rule.description.strip():
        raise CatalogError(f"{name} needs a description, the sentence that the admin reads")
    if len(rule.description) > RULE_SENTENCE_MAX_CHARS:
        raise CatalogError(f"{name} has a description of more than {RULE_SENTENCE_MAX_CHARS} characters")
    if not rule.form_field:
        raise CatalogError(f"{name} needs a form_field, the field that shows the sentence")
    field = form.get(rule.form_field)
    if field is None:
        raise CatalogError(f"{name} has the form_field {rule.form_field}, which the form does not have")
    if field.airbyte_secret:
        raise CatalogError(f"{name} has the form_field {rule.form_field}, which is a secret field")
    schema = rule.model_extra or {}
    plain = {key for key, field in form.items() if not field.airbyte_secret}
    problem = rule_problem(schema, plain, connector.descriptor.egress_fields.keys())
    if problem:
        raise CatalogError(f"{name} {problem}")
    return CatalogRule(field=rule.form_field, message=rule.description, schema=schema)


def _form_rules(connector: Connector) -> tuple[CatalogRule, ...]:
    descriptor = connector.descriptor
    rules: dict[str, CatalogRule] = {}
    for number, entry in enumerate(connector.spec.all_of, start=1):
        if not entry.is_for_the_form():
            continue
        name = f"{descriptor.name}: allOf entry {number}"
        if descriptor.secret.from_connector:
            raise CatalogError(
                f"{name} is a rule, but this connector has no form. Move the rule to {descriptor.secret.from_connector}"
            )
        rule = _catalog_rule(name, entry, connector)
        if rule.field in rules:
            raise CatalogError(f"{name} has the form_field {rule.field} of an earlier rule. A field shows one sentence")
        rules[rule.field] = rule
    return tuple(rules.values())


def check_connector(connector: Connector) -> None:
    descriptor = connector.descriptor
    form = form_properties(connector)

    for key, field in form.items():
        _check_words(f"{descriptor.name}.{key}", field)
    _form_rules(connector)

    unlisted = sorted(
        key
        for key, field in form.items()
        if _names_a_network_address(key, field) and key not in descriptor.egress_fields
    )
    if unlisted:
        raise CatalogError(f"{descriptor.name}: list the network fields {', '.join(unlisted)} in egress_fields")

    plain = sorted(key for key, field in form.items() if _names_a_credential(key) and not field.airbyte_secret)
    if plain:
        raise CatalogError(f"{descriptor.name}: mark the credential fields {', '.join(plain)} airbyte_secret")

    unknown = sorted(set(descriptor.egress_fields) - set(form))
    if unknown:
        raise CatalogError(f"{descriptor.name}: egress_fields names {', '.join(unknown)}, which the form does not have")

    unknown = sorted(set(descriptor.credential_route_fields) - set(form))
    if unknown:
        raise CatalogError(
            f"{descriptor.name}: credential_route_fields names {', '.join(unknown)}, which the form does not have"
        )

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
    if field.items and "minLength" in (field.items.model_extra or {}):
        return "sets minLength on its items. Delete it: the API refuses an empty item in every list"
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
    if connector.descriptor.settings.fields:
        return "the descriptor has settings.fields"
    combinator = connector.spec.combinator()
    if combinator:
        return f"the spec uses {combinator}"
    if not all(rule.is_for_the_form() for rule in connector.spec.all_of):
        return "the spec uses allOf"
    unknown = connector.spec.unknown_keywords()
    if unknown:
        return f"the spec uses {', '.join(unknown)}"
    for key, field in form_properties(connector).items():
        problem = _field_problem(field)
        if problem:
            return f"{key} {problem}"
    return None


def _catalog_field(key: str, field: Property, connector: Connector) -> CatalogField:
    text = field.items if field.type == "array" and field.items else field
    return CatalogField(
        key=key,
        title=field.title,
        description=field.description,
        type=str(field.type),
        items=None if text is field else str(text.type),
        required=key in _required(connector),
        secret=field.airbyte_secret,
        default=field.default,
        order=field.order,
        format=text.format,
        pattern=text.pattern,
        network=connector.descriptor.egress_fields.get(key),
        credential_route=key in connector.descriptor.credential_route_fields,
        multiline=field.multiline or None,
        minimum=field.minimum,
        maximum=field.maximum,
        min_length=field.min_length,
        max_length=field.max_length,
        min_items=field.min_items,
        max_items=field.max_items,
    )


def _form_fields(connector: Connector) -> tuple[CatalogField, ...]:
    fields = (_catalog_field(key, field, connector) for key, field in form_properties(connector).items())
    return tuple(sorted(fields, key=lambda field: (field.order is None, field.order or 0, field.key)))


def catalog_entry(connector: Connector, bundled: Iterable[BundledConnector]) -> CatalogEntry:
    descriptor = connector.descriptor
    ui_supported = unsupported_reason(connector) is None
    return CatalogEntry(
        name=descriptor.name,
        title=descriptor.title,
        area=connector.area,
        readme=connector.readme,
        schedule=descriptor.schedule,
        ui_supported=ui_supported,
        bundled_connectors=tuple(sorted(bundled, key=lambda connector: connector.name)),
        fields=_form_fields(connector) if ui_supported else (),
        rules=(_form_rules(connector) or None) if ui_supported else None,
    )


def main_connector(bundled: Connector, by_name: Mapping[str, Connector]) -> str:
    name = bundled.descriptor.name
    main_name = bundled.descriptor.secret.from_connector or ""
    main = by_name.get(main_name)
    if main is None:
        raise CatalogError(f"{name}: secret.from_connector names {main_name}, which has no descriptor")
    if main.descriptor.secret.from_connector:
        raise CatalogError(f"{name}: main connector {main_name} is also a bundled connector")

    spec_required = set(bundled.spec.required) & set(form_properties(bundled))
    required = set(bundled.descriptor.secret.required_fields) | spec_required
    missing = sorted(required - set(form_properties(main)))
    if missing:
        raise CatalogError(f"{name}: required fields {', '.join(missing)} are not fields of main connector {main_name}")
    optional = sorted(required - _required(main))
    if optional:
        raise CatalogError(f"{name}: required fields {', '.join(optional)} are optional in main connector {main_name}")
    return main_name


def _browser_compiles(patterns: list[str]) -> list[bool]:
    try:
        run = subprocess.run(
            ["node", "-e", BROWSER_PATTERN_CHECK],
            input=json.dumps(patterns),
            capture_output=True,
            check=True,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError) as error:
        raise CatalogError(f"the pattern check needs Node.js 20 or later on PATH: {error}") from None
    return json.loads(run.stdout)


def check_patterns(entries: Iterable[CatalogEntry]) -> None:
    served: dict[str, str] = {}
    for entry in entries:
        served |= {f"{entry.name}.{field.key}": field.pattern for field in entry.fields if field.pattern}
    if not served:
        return
    compiles = _browser_compiles(list(served.values()))
    invalid = [name for name, valid in zip(served, compiles, strict=True) if not valid]
    if invalid:
        raise CatalogError(
            f"the patterns of {', '.join(invalid)} do not compile with the v flag of an HTML pattern attribute; "
            "escape ( ) [ ] { } / - | inside a character class"
        )


def load_connectors(repo_root: Path) -> list[Connector]:
    descriptors = sorted((repo_root / CONNECTORS_DIR).glob("*/*/descriptor.yaml"))
    return [load_connector(repo_root, path) for path in descriptors]


def missing_forms(connectors: Iterable[Connector]) -> list[str]:
    main = (connector for connector in connectors if not connector.descriptor.secret.from_connector)
    reasons = ((connector.descriptor.name, unsupported_reason(connector)) for connector in main)
    return [f"{name} has no form: {reason}" for name, reason in reasons if reason]


def build_catalog(repo_root: Path) -> tuple[CatalogEntry, ...]:
    return catalog_of(load_connectors(repo_root))


def catalog_of(connectors: Sequence[Connector]) -> tuple[CatalogEntry, ...]:
    for connector in connectors:
        check_connector(connector)

    by_name = {connector.descriptor.name: connector for connector in connectors}
    if len(by_name) != len(connectors):
        names = [connector.descriptor.name for connector in connectors]
        duplicates = sorted({name for name in names if names.count(name) > 1})
        raise CatalogError(f"two descriptors name the connector {', '.join(duplicates)}")
    bundles: dict[str, list[BundledConnector]] = {}
    for connector in connectors:
        if connector.descriptor.secret.from_connector:
            bundled = BundledConnector(name=connector.descriptor.name, title=connector.descriptor.title)
            bundles.setdefault(main_connector(connector, by_name), []).append(bundled)

    entries = (
        catalog_entry(connector, bundles.get(connector.descriptor.name, ()))
        for connector in connectors
        if not connector.descriptor.secret.from_connector
    )
    catalog = tuple(sorted(entries, key=lambda entry: entry.name))
    check_patterns(catalog)
    return catalog


def _without_absent_keys(pairs: list[tuple[str, object]]) -> dict[str, object]:
    return {key: value for key, value in pairs if value is not None or key not in OPTIONAL_KEYS}


def render(entries: Iterable[CatalogEntry]) -> str:
    document = {"connectors": [dataclasses.asdict(entry, dict_factory=_without_absent_keys) for entry in entries]}
    return json.dumps(document, indent=2, sort_keys=True, ensure_ascii=False) + "\n"


def stale_message(committed: str | None, generated: str) -> str | None:
    if committed is None:
        return f"{CATALOG_PATH} is missing.\nRegenerate: {REGENERATE}"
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
        connectors = load_connectors(args.repo_root)
        generated = render(catalog_of(connectors))
        sys.stderr.writelines(f"connector catalog: {line}\n" for line in missing_forms(connectors))
        if not args.check:
            output.write_text(generated, encoding="utf-8")
            return 0
        committed = output.read_bytes().decode("utf-8") if output.is_file() else None
        problem = stale_message(committed, generated)
    except (CatalogError, OSError) as error:
        sys.stderr.write(f"connector catalog: {error}\n")
        return 1

    if problem:
        sys.stderr.write(f"{problem}\n")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
