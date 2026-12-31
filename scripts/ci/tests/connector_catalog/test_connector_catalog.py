from __future__ import annotations

import json
import re
import shutil
import sys
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest
import yaml

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import connector_catalog as catalog
from connector_catalog import (
    CatalogError,
    CdkSpec,
    ConnectionSpec,
    Descriptor,
    Items,
    NocodeManifest,
    NocodeSpec,
    PlatformConfig,
    Property,
    SecretBlock,
    SettingsBlock,
)

if TYPE_CHECKING:
    from collections.abc import Sequence

REPO_ROOT = Path(__file__).resolve().parents[4]
HELP_PATTERNS = ("Needs ", "If empty, ")
HELP_SENTENCES = {
    "Use the format YYYY-MM-DD.",
    "Without TLS, the password travels unencrypted.",
    "On gitlab.com, enter false.",
    "Each value is a regular expression that can match any part of the path.",
    "Each value is a regular expression that can match any part of the repository slug.",
    "Include the API path, for example https://zulip.example.com/api.",
}
PLATFORM_PROPERTIES = {"insight_tenant_id": Property(type="string"), "insight_source_id": Property(type="string")}


def descriptor(name: str = "example", **overrides: Any) -> Descriptor:
    return Descriptor(name=name, title="Example", schedule=("0 4 * * *",), **overrides)


def spec(properties: dict[str, Property], required: Sequence[str] = (), **overrides: Any) -> ConnectionSpec:
    return ConnectionSpec(
        properties={**PLATFORM_PROPERTIES, **properties},
        required=("insight_tenant_id", "insight_source_id", *required),
        **overrides,
    )


def write_connector(root: Path, desc: Descriptor, connection: ConnectionSpec, *, cdk: bool = False) -> Path:
    directory = root / catalog.CONNECTORS_DIR / "example-area" / desc.name
    directory.mkdir(parents=True)
    if cdk:
        desc = desc.model_copy(update={"type": "cdk"})
        spec_file = directory / "source_example" / "spec.json"
        spec_file.parent.mkdir()
        document = CdkSpec(connection_specification=connection).model_dump(
            mode="json", by_alias=True, exclude_none=True
        )
        spec_file.write_text(json.dumps(document), encoding="utf-8")
    else:
        manifest = NocodeManifest(spec=NocodeSpec(connection_specification=connection))
        document = manifest.model_dump(mode="json", by_alias=True, exclude_none=True)
        (directory / "connector.yaml").write_text(yaml.safe_dump(document), encoding="utf-8")
    (directory / "descriptor.yaml").write_text(yaml.safe_dump(desc.model_dump(mode="json")), encoding="utf-8")
    return directory


def only_entry(root: Path) -> catalog.CatalogEntry:
    (entry,) = catalog.build_catalog(root)
    return entry


def field(key: str, **overrides: Any) -> catalog.CatalogField:
    values: dict[str, Any] = {
        "title": None,
        "description": None,
        "type": "string",
        "items": None,
        "required": False,
        "secret": False,
        "default": None,
        "order": None,
        "format": None,
        "pattern": None,
        "network": None,
        "credential_route": False,
        "multiline": None,
        "minimum": None,
        "maximum": None,
        "min_length": None,
        "max_length": None,
        "min_items": None,
        "max_items": None,
    }
    return catalog.CatalogField(key=key, **{**values, **overrides})


@pytest.mark.parametrize(
    ("git_proxy", "properties", "expected_keys"),
    [
        (
            True,
            {
                "example_token": Property(type="string", airbyte_secret=True),
                "git_proxy_url": Property(type="string"),
                "git_proxy_token": Property(type="string", airbyte_secret=True),
            },
            ["example_token"],
        ),
        (
            False,
            {
                "example_token": Property(type="string", airbyte_secret=True),
                "git_proxy_token": Property(type="string", airbyte_secret=True),
            },
            ["example_token", "git_proxy_token"],
        ),
    ],
)
def test_the_form_leaves_out_the_fields_that_reconcile_injects(
    tmp_path: Path, git_proxy: bool, properties: dict[str, Property], expected_keys: list[str]
) -> None:
    write_connector(tmp_path, descriptor(platform_config=PlatformConfig(git_proxy=git_proxy)), spec(properties))

    keys = [form_field.key for form_field in only_entry(tmp_path).fields]

    assert keys == expected_keys, f"git_proxy={git_proxy}"


@pytest.mark.parametrize(
    ("properties", "spec_required", "overrides", "expected"),
    [
        pytest.param(
            {"example_token": Property(type="string", airbyte_secret=True, title="Token", description="An API token")},
            (),
            {},
            field("example_token", secret=True, title="Token", description="An API token"),
            id="secret",
        ),
        pytest.param(
            {"example_name": Property(type="string")},
            ("example_name",),
            {},
            field("example_name", required=True),
            id="required by the spec",
        ),
        pytest.param(
            {"example_name": Property(type="string", default="")},
            (),
            {"secret": SecretBlock(required_fields=("example_name",))},
            field("example_name", required=True, default=""),
            id="required by the descriptor",
        ),
        pytest.param(
            {"example_orgs": Property(type="array", items=Items(type="string"))},
            (),
            {},
            field("example_orgs", type="array", items="string"),
            id="array of strings",
        ),
        pytest.param(
            {"example_ids": Property(type="array", items=Items(type="integer"), default=[])},
            (),
            {},
            field("example_ids", type="array", items="integer", default=[]),
            id="array of integers",
        ),
        pytest.param(
            {"example_flag": Property(type="boolean", default=True, order=4)},
            (),
            {},
            field("example_flag", type="boolean", default=True, order=4),
            id="boolean with a default",
        ),
        pytest.param(
            {"example_since": Property(type="string", format="date", pattern="^[0-9\\-]+$")},
            (),
            {},
            field("example_since", format="date", pattern="^[0-9\\-]+$"),
            id="format and pattern",
        ),
        pytest.param(
            {"example_page_size": Property(type="integer", minimum=1, maximum=300)},
            (),
            {},
            field("example_page_size", type="integer", minimum=1, maximum=300),
            id="integer bounds",
        ),
        pytest.param(
            {"example_name": Property(type="string", minLength=1, maxLength=64)},
            (),
            {},
            field("example_name", min_length=1, max_length=64),
            id="length bounds",
        ),
        pytest.param(
            {"example_ids": Property(type="array", items=Items(type="integer"), minItems=1, maxItems=10)},
            (),
            {},
            field("example_ids", type="array", items="integer", min_items=1, max_items=10),
            id="item count bounds",
        ),
        pytest.param(
            {"example_filter": Property(type="string", format="regex")},
            (),
            {},
            field("example_filter", format="regex"),
            id="regular expression",
        ),
        pytest.param(
            {"example_filters": Property(type="array", items=Items(type="string", format="regex"))},
            (),
            {},
            field("example_filters", type="array", items="string", format="regex"),
            id="list of regular expressions",
        ),
        pytest.param(
            {"example_names": Property(type="array", items=Items(type="string", pattern="^[a-z]+$"))},
            (),
            {},
            field("example_names", type="array", items="string", pattern="^[a-z]+$"),
            id="list with a pattern for each item",
        ),
        pytest.param(
            {"example_certificate": Property(type="string", multiline=True)},
            (),
            {},
            field("example_certificate", multiline=True),
            id="long text",
        ),
        pytest.param(
            {"example_names": Property(type="array", items=Items(type="string"), multiline=True, maxItems=5000)},
            (),
            {},
            field("example_names", type="array", items="string", multiline=True, max_items=5000),
            id="long list",
        ),
        pytest.param(
            {"example_url": Property(type="string")},
            (),
            {"egress_fields": {"example_url": "url"}},
            field("example_url", network="url"),
            id="url field",
        ),
        pytest.param(
            {"example_domain": Property(type="string")},
            (),
            {"egress_fields": {"example_domain": "host"}},
            field("example_domain", network="host"),
            id="host field",
        ),
        pytest.param(
            {"example_port": Property(type="integer")},
            (),
            {"credential_route_fields": ("example_port",)},
            field("example_port", type="integer", credential_route=True),
            id="credential route field",
        ),
    ],
)
@pytest.mark.parametrize("cdk", [False, True], ids=["nocode", "cdk"])
def test_a_form_field_carries_what_the_spec_and_descriptor_say(
    tmp_path: Path,
    cdk: bool,
    properties: dict[str, Property],
    spec_required: tuple[str, ...],
    overrides: dict[str, Any],
    expected: catalog.CatalogField,
) -> None:
    write_connector(tmp_path, descriptor(**overrides), spec(properties, spec_required), cdk=cdk)

    assert only_entry(tmp_path).fields == (expected,)


def test_form_fields_follow_their_order_and_unordered_fields_come_last(tmp_path: Path) -> None:
    properties = {
        "example_b": Property(type="string", order=3),
        "example_a": Property(type="string"),
        "example_d": Property(type="string", order=1),
        "example_c": Property(type="string", order=2),
    }
    write_connector(tmp_path, descriptor(), spec(properties))

    keys = [form_field.key for form_field in only_entry(tmp_path).fields]

    assert keys == ["example_d", "example_c", "example_b", "example_a"]


@pytest.mark.parametrize(
    ("properties", "spec_overrides", "descriptor_overrides"),
    [
        pytest.param({}, {"one_of": [{"required": ["example_a"]}]}, {}, id="oneOf in the spec"),
        pytest.param({}, {"any_of": [{"required": ["example_a"]}]}, {}, id="anyOf in the spec"),
        pytest.param({}, {"all_of": [{"required": ["example_a"]}]}, {}, id="allOf in the spec"),
        pytest.param(
            {"example_b": Property(type="string", one_of=[{"format": "date"}, {"format": "date-time"}])},
            {},
            {},
            id="oneOf in a field",
        ),
        pytest.param({"example_b": Property(type="string", allOf=[{"minLength": 1}])}, {}, {}, id="allOf in a field"),
        pytest.param({"example_b": Property(type="object")}, {}, {}, id="nested object"),
        pytest.param({"example_b": Property(type="array", items=Items(type="object"))}, {}, {}, id="array of objects"),
        pytest.param({"example_b": Property(type="array")}, {}, {}, id="array without items"),
        pytest.param({"example_b": Property(type="number")}, {}, {}, id="number type"),
        pytest.param({"example_b": Property(type=("string", "null"))}, {}, {}, id="list of types"),
        pytest.param({"example_b": Property(type="string", enum=["a", "b"])}, {}, {}, id="enum in a field"),
        pytest.param({"example_b": Property(type="string", const="a")}, {}, {}, id="const in a field"),
        pytest.param({"example_b": Property(type="string", airbyte_hidden=True)}, {}, {}, id="hidden field"),
        pytest.param({"example_b": Property(type="string", **{"not": {"pattern": "^$"}})}, {}, {}, id="not in a field"),
        pytest.param(
            {"example_b": Property(type="string", dependencies={"example_a": ["example_b"]})},
            {},
            {},
            id="dependencies in a field",
        ),
        pytest.param(
            {"example_b": Property(type="array", items=Items(type="string", enum=["a"]))}, {}, {}, id="enum in items"
        ),
        pytest.param({"example_b": Property(type="integer", exclusiveMinimum=0)}, {}, {}, id="exclusiveMinimum"),
        pytest.param({"example_b": Property(type="integer", exclusiveMaximum=9)}, {}, {}, id="exclusiveMaximum"),
        pytest.param(
            {"example_b": Property(type="array", items=Items(type="string"), uniqueItems=True)},
            {},
            {},
            id="uniqueItems",
        ),
        pytest.param(
            {"example_b": Property(type="array", items=Items(type="string", minLength=1))},
            {},
            {},
            id="minLength in items",
        ),
        pytest.param(
            {"example_b": Property(type="array", items=Items(type="string", maxLength=9))},
            {},
            {},
            id="maxLength in items",
        ),
        pytest.param(
            {},
            {"if": {"required": ["example_a"]}, "then": {"required": ["example_b"]}},
            {},
            id="if and then in the spec",
        ),
        pytest.param(
            {}, {}, {"settings": SettingsBlock(fields=("example_a",))}, id="settings fields in the descriptor"
        ),
    ],
)
def test_a_feature_a_flat_form_cannot_show_leaves_the_connector_to_the_operator(
    tmp_path: Path,
    properties: dict[str, Property],
    spec_overrides: dict[str, Any],
    descriptor_overrides: dict[str, Any],
) -> None:
    connection = spec({"example_a": Property(type="string"), **properties}, **spec_overrides)
    write_connector(tmp_path, descriptor(**descriptor_overrides), connection)

    entry = only_entry(tmp_path)

    assert (entry.ui_supported, entry.fields) == (False, ())


@pytest.mark.parametrize(
    ("example", "reason"),
    [
        (Property(type="string", enum=["a"]), "example_a uses enum"),
        (
            Property(type="array", items=Items(type="string", minLength=1)),
            "example_a sets minLength on its items. Delete it: the API refuses an empty item in every list",
        ),
    ],
)
def test_the_reason_names_what_the_form_cannot_show(tmp_path: Path, example: Property, reason: str) -> None:
    write_connector(tmp_path, descriptor(), spec({"example_a": example}))
    (connector,) = (catalog.load_connector(tmp_path, path) for path in tmp_path.rglob("descriptor.yaml"))

    assert catalog.unsupported_reason(connector) == reason


@pytest.mark.parametrize(
    ("example", "message"),
    [
        (
            Property(type="array", items=Items(type="string"), format="regex"),
            "example.example_a: move format from the list to its items",
        ),
        (
            Property(type="array", items=Items(type="string"), pattern="^a$"),
            "example.example_a: move pattern from the list to its items",
        ),
        (
            Property(type="integer", multiline=True),
            "example.example_a: delete multiline, only a text or a list can have it",
        ),
        (
            Property(type="boolean", multiline=True),
            "example.example_a: delete multiline, only a text or a list can have it",
        ),
        (
            Property(type="string", airbyte_secret=True, multiline=True),
            "example.example_a: delete multiline, the form cannot hide a secret in a box with many lines",
        ),
        (
            Property(type="array", items=Items(type="string"), airbyte_secret=True, multiline=True),
            "example.example_a: delete multiline, the form cannot hide a secret in a box with many lines",
        ),
    ],
)
def test_a_word_in_the_wrong_place_stops_the_build(tmp_path: Path, example: Property, message: str) -> None:
    write_connector(tmp_path, descriptor(), spec({"example_a": example}))

    with pytest.raises(CatalogError, match=re.escape(message)):
        catalog.build_catalog(tmp_path)


RULE_SENTENCE = "On example.com, enter at least one group."
RULE_SCHEMA = {"if": {"required": ["example_a"]}, "then": {"required": ["example_groups"]}}
RULE_PROPERTIES = {
    "example_a": Property(type="string"),
    "example_groups": Property(type="array", items=Items(type="string")),
    "example_token": Property(type="string", airbyte_secret=True),
}


@pytest.mark.parametrize(
    ("words", "message"),
    [
        pytest.param({"form_field": "example_groups"}, "needs a description", id="no sentence"),
        pytest.param({"form_field": "example_groups", "description": ""}, "needs a description", id="empty sentence"),
        pytest.param({"description": RULE_SENTENCE}, "needs a form_field", id="no field"),
        pytest.param(
            {"description": RULE_SENTENCE, "form_field": "example_missing"},
            "has the form_field example_missing, which the form does not have",
            id="unknown field",
        ),
        pytest.param(
            {"description": RULE_SENTENCE, "form_field": "insight_source_id"},
            "has the form_field insight_source_id, which the form does not have",
            id="field that reconcile injects",
        ),
        pytest.param(
            {"description": RULE_SENTENCE, "form_field": "example_token"},
            "has the form_field example_token, which is a secret field",
            id="secret field",
        ),
    ],
)
def test_a_rule_that_the_form_cannot_show_stops_the_build(tmp_path: Path, words: dict[str, str], message: str) -> None:
    valid = {"description": RULE_SENTENCE, "form_field": "example_groups", **RULE_SCHEMA}
    write_connector(tmp_path, descriptor(), spec(RULE_PROPERTIES, all_of=[valid, {**words, **RULE_SCHEMA}]))

    with pytest.raises(CatalogError, match=re.escape(f"example: allOf entry 2 {message}")):
        catalog.build_catalog(tmp_path)


def rule_of(**schema: Any) -> dict[str, Any]:
    return {"description": RULE_SENTENCE, "form_field": "example_groups", **schema}


def patterned(pattern: str, key: str = "example_url") -> dict[str, Any]:
    return rule_of(**{"if": {"properties": {key: {"pattern": pattern}}}})


@pytest.mark.parametrize(
    ("rule", "message"),
    [
        pytest.param({**rule_of(**RULE_SCHEMA), "description": " \n"}, "needs a description", id="blank sentence"),
        pytest.param(
            {**rule_of(**RULE_SCHEMA), "description": "x" * 201},
            "has a description of more than 200 characters",
            id="long sentence",
        ),
        pytest.param(rule_of(), "has no schema word", id="no schema word"),
        pytest.param(rule_of(required="example_a"), "is not a valid JSON Schema: $.required", id="invalid schema"),
        pytest.param(patterned("("), "has the pattern (, which does not compile", id="pattern that does not compile"),
        pytest.param(
            rule_of(dependencies={"example_a": ["example_groups"]}), "uses dependencies", id="word of draft-07 only"
        ),
        pytest.param(
            rule_of(dependentRequired={"example_a": ["example_groups"]}),
            "uses dependentRequired",
            id="word of draft 2020-12 only",
        ),
        pytest.param(
            rule_of(then={"properties": {"example_a": {"format": "date"}}}), "uses format", id="word in a nested schema"
        ),
        pytest.param(rule_of(iff={"required": ["example_a"]}), "uses iff", id="misspelt word"),
        pytest.param(rule_of(anyOf=[{"required": ["example_token"]}]), "names example_token", id="secret in required"),
        pytest.param(
            rule_of(**{"not": {"properties": {"example_token": {"const": "x"}}}}),
            "names example_token",
            id="secret in properties",
        ),
        pytest.param(rule_of(required=["example_group"]), "names example_group.", id="misspelt field"),
        pytest.param(rule_of(required=["insight_source_id"]), "names insight_source_id", id="injected field"),
        pytest.param(patterned(r"^\d+"), "has the pattern", id="digit class"),
        pytest.param(patterned("(?i)example"), "has the pattern", id="inline flag"),
        pytest.param(patterned(r"example\Z"), "has the pattern", id="end of text in Python"),
        pytest.param(patterned("(?!x)y"), "has the pattern", id="look-ahead"),
        pytest.param(patterned("[a&&b]"), "has the pattern", id="set operation in Rust"),
        pytest.param(patterned("a++"), "has the pattern", id="possessive repeat in Python"),
        pytest.param(patterned("a{,3}"), "has the pattern", id="repeat without a minimum"),
        pytest.param(patterned("^a$", key="example_a"), "has $ in the pattern", id="end anchor on a plain text"),
    ],
)
def test_a_rule_that_python_and_the_service_can_read_differently_stops_the_build(
    tmp_path: Path, rule: dict[str, Any], message: str
) -> None:
    properties = {**RULE_PROPERTIES, "example_url": Property(type="string", format="uri")}
    desc = descriptor(egress_fields={"example_url": "url"})
    write_connector(tmp_path, desc, spec(properties, all_of=[rule]))

    with pytest.raises(CatalogError, match=re.escape(f"example: allOf entry 1 {message}")):
        catalog.build_catalog(tmp_path)


@pytest.mark.parametrize(
    "rule",
    [
        pytest.param(patterned(r"^https?://(?:[Ww]{3}\.)?example\.com\.?(:[0-9]+)?([/?#].*)?$"), id="address"),
        pytest.param(patterned(r"[^a-z_\-]|\$", key="example_a"), id="escaped dollar on a plain text"),
        pytest.param(rule_of(properties={"example_a": {"enum": ["format", "$ref"]}}), id="word as a value"),
        pytest.param(rule_of(properties={"example_a": False}), id="field that must be absent"),
    ],
)
def test_a_portable_rule_reaches_the_catalog(tmp_path: Path, rule: dict[str, Any]) -> None:
    properties = {**RULE_PROPERTIES, "example_url": Property(type="string", format="uri")}
    desc = descriptor(egress_fields={"example_url": "url"})
    write_connector(tmp_path, desc, spec(properties, all_of=[rule]))

    assert len(only_entry(tmp_path).rules or ()) == 1


@pytest.mark.parametrize(
    ("pattern", "accepted"), [("a{1,300}", True), ("a{5000000}", False), ("a{99999999999}", False)]
)
def test_a_repeat_count_in_a_rule_has_at_most_three_digits(tmp_path: Path, pattern: str, accepted: bool) -> None:
    write_connector(tmp_path, descriptor(), spec(RULE_PROPERTIES, all_of=[patterned(pattern, key="example_a")]))

    if accepted:
        assert only_entry(tmp_path).rules
        return
    with pytest.raises(CatalogError, match=re.escape(f"example: allOf entry 1 has the pattern {pattern},")):
        catalog.build_catalog(tmp_path)


def test_two_rules_on_one_field_stop_the_build(tmp_path: Path) -> None:
    rule = rule_of(**RULE_SCHEMA)
    write_connector(tmp_path, descriptor(), spec(RULE_PROPERTIES, all_of=[rule, rule]))

    with pytest.raises(CatalogError, match="allOf entry 2 has the form_field example_groups of an earlier rule"):
        catalog.build_catalog(tmp_path)


def test_a_rule_of_a_bundled_connector_stops_the_build(tmp_path: Path) -> None:
    write_connector(tmp_path, descriptor(), spec(RULE_PROPERTIES))
    bundled = descriptor("example-part", secret=SecretBlock(from_connector="example"))
    write_connector(tmp_path, bundled, spec(RULE_PROPERTIES, all_of=[rule_of(**RULE_SCHEMA)]))

    with pytest.raises(CatalogError, match="example-part: allOf entry 1 .* Move the rule to example"):
        catalog.build_catalog(tmp_path)


def test_a_rule_gives_its_sentence_its_field_and_its_schema_to_the_catalog(tmp_path: Path) -> None:
    rule = {"description": RULE_SENTENCE, "form_field": "example_groups", **RULE_SCHEMA}
    write_connector(tmp_path, descriptor(), spec(RULE_PROPERTIES, all_of=[rule]))

    served = json.loads(catalog.render(catalog.build_catalog(tmp_path)))["connectors"][0]

    assert served["ui_supported"] is True
    assert served["rules"] == [{"field": "example_groups", "message": RULE_SENTENCE, "schema": RULE_SCHEMA}]


def test_an_entry_without_a_rule_has_no_rules_key(tmp_path: Path) -> None:
    write_connector(tmp_path, descriptor(), spec(RULE_PROPERTIES))

    served = json.loads(catalog.render(catalog.build_catalog(tmp_path)))["connectors"][0]

    assert "rules" not in served


def test_one_rule_without_a_sentence_and_a_field_leaves_the_connector_to_the_operator(tmp_path: Path) -> None:
    rule = {"description": RULE_SENTENCE, "form_field": "example_groups", **RULE_SCHEMA}
    write_connector(tmp_path, descriptor(), spec(RULE_PROPERTIES, all_of=[rule, RULE_SCHEMA]))

    assert catalog.missing_forms(catalog.load_connectors(tmp_path)) == ["example has no form: the spec uses allOf"]
    assert only_entry(tmp_path).rules is None


@pytest.mark.parametrize("args", [[], ["--check"]], ids=["write", "check"])
def test_a_run_names_each_connector_without_a_form_and_the_reason(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], args: list[str]
) -> None:
    (tmp_path / catalog.CATALOG_PATH).parent.mkdir(parents=True)
    write_connector(tmp_path, descriptor("example-form"), spec({"example_a": Property(type="string")}))
    write_connector(tmp_path, descriptor("example-plain"), spec({"example_a": Property(type="string", enum=["a"])}))

    catalog.main([*args, "--repo-root", str(tmp_path)])

    report = [line for line in capsys.readouterr().err.splitlines() if "has no form" in line]
    assert report == ["connector catalog: example-plain has no form: example_a uses enum"]


def test_documentation_keywords_keep_the_form(tmp_path: Path) -> None:
    properties = {
        "example_a": Property(type="string", examples=["example"], minLength=1, maxLength=64),
        "example_b": Property(type="integer", minimum=1, maximum=100),
        "example_c": Property(type="array", items=Items(type="string"), minItems=1, maxItems=9),
    }
    connection = spec(
        properties,
        title="Example",
        type="object",
        additionalProperties=True,
        **{"$schema": "http://json-schema.org/draft-07/schema#"},
    )
    write_connector(tmp_path, descriptor(), connection)

    assert only_entry(tmp_path).ui_supported is True


def test_a_flat_spec_gives_a_form(tmp_path: Path) -> None:
    write_connector(tmp_path, descriptor(), spec({"example_a": Property(type="string")}))

    entry = only_entry(tmp_path)

    assert (entry.ui_supported, [form_field.key for form_field in entry.fields]) == (True, ["example_a"])


@pytest.mark.parametrize(
    ("key", "network_format"),
    [
        ("example_url", None),
        ("example_host", None),
        ("example_server", None),
        ("example_address", "uri"),
        ("url", None),
        ("endpoint", None),
        ("baseUrl", None),
        ("example-api-hostname", None),
        ("serverURI", None),
    ],
)
def test_a_network_field_must_be_listed_in_egress_fields(tmp_path: Path, key: str, network_format: str | None) -> None:
    write_connector(tmp_path, descriptor(), spec({key: Property(type="string", format=network_format)}))

    with pytest.raises(CatalogError, match=f"list the network fields {key} in egress_fields"):
        catalog.build_catalog(tmp_path)


@pytest.mark.parametrize(
    "addresses",
    [
        pytest.param(Property(type="string", format="uri"), id="one address"),
        pytest.param(Property(type="array", items=Items(type="string", format="uri")), id="list of addresses"),
    ],
)
def test_a_uri_format_needs_an_egress_rule_and_the_field_gets_its_network_kind(
    tmp_path: Path, addresses: Property
) -> None:
    connection = spec({"example_mirrors": addresses})
    unlisted = tmp_path / "unlisted"
    listed = tmp_path / "listed"
    write_connector(unlisted, descriptor(), connection)
    write_connector(listed, descriptor(egress_fields={"example_mirrors": "url"}), connection)

    with pytest.raises(CatalogError, match="list the network fields example_mirrors in egress_fields"):
        catalog.build_catalog(unlisted)

    assert [form_field.network for form_field in only_entry(listed).fields] == ["url"]


@pytest.mark.parametrize(
    "key", ["example_subdomain", "example_domain", "example_hosting_plan", "example_curly", "example_keywords"]
)
def test_a_key_that_only_contains_a_network_or_credential_word_is_a_plain_field(tmp_path: Path, key: str) -> None:
    write_connector(tmp_path, descriptor(), spec({key: Property(type="string")}))

    assert only_entry(tmp_path).fields == (field(key),)


@pytest.mark.parametrize(("connector", "key"), [("zendesk", "zendesk_subdomain"), ("bamboohr", "bamboohr_domain")])
def test_a_bare_subdomain_field_is_not_a_network_field(connector: str, key: str) -> None:
    entries = {entry.name: entry for entry in catalog.build_catalog(REPO_ROOT)}

    (subdomain,) = (form_field for form_field in entries[connector].fields if form_field.key == key)

    assert subdomain.network is None, f"{connector}.{key}: the host check refuses a value without a dot"
    assert subdomain.pattern is not None, f"{connector}.{key}: without a pattern, a value can name another host"


@pytest.mark.parametrize(
    "pattern",
    [
        pytest.param("^[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?$", id="old zendesk and bamboohr subdomain"),
        pytest.param("^https://\\S+[^/]$", id="old allure url"),
        pytest.param("^[0-9-]+$", id="trailing hyphen in a class"),
        pytest.param("a)|(b", id="compiles only inside the anchor group"),
    ],
)
def test_a_pattern_a_browser_input_cannot_compile_is_refused(tmp_path: Path, pattern: str) -> None:
    properties = {
        "example_a": Property(type="string", pattern=pattern),
        "example_b": Property(type="array", items=Items(type="string", pattern=pattern)),
    }
    write_connector(tmp_path, descriptor(), spec(properties))

    with pytest.raises(CatalogError, match="example.example_a, example.example_b"):
        catalog.build_catalog(tmp_path)


def test_the_form_requires_every_field_that_reconcile_requires_in_the_secret() -> None:
    entries = {entry.name: entry for entry in catalog.build_catalog(REPO_ROOT)}
    descriptors = sorted((REPO_ROOT / catalog.CONNECTORS_DIR).glob("*/*/descriptor.yaml"))
    missing = []
    for path in descriptors:
        desc = catalog.load_connector(REPO_ROOT, path).descriptor
        entry = entries[desc.secret.from_connector or desc.name]
        if not entry.ui_supported:
            continue
        required = {form_field.key for form_field in entry.fields if form_field.required}
        missing += [f"{desc.name}.{key}" for key in desc.secret.required_fields if key not in required]

    assert missing == [], "the API must refuse a create that reconcile would refuse"


def test_the_catalog_marks_each_field_that_picks_where_or_as_whom_a_saved_credential_is_used() -> None:
    marked = sorted(
        f"{entry.name}.{form_field.key}"
        for entry in catalog.build_catalog(REPO_ROOT)
        for form_field in entry.fields
        if form_field.credential_route
    )

    assert marked == [
        "active-directory.ad_bind_dn",
        "active-directory.ad_port",
        "active-directory.ad_use_ssl",
        "bamboohr.bamboohr_domain",
        "bitbucket-cloud.bitbucket_username",
        "chatgpt-team.chatgpt_account_id",
        "chatgpt-team.chatgpt_org_id",
        "claude-team-invoices.claude_org_id",
        "claude-team.claude_org_id",
        "compass.atlassian_cloud_id",
        "compass.atlassian_email",
        "confluence.confluence_email",
        "jira.jira_email",
        "m365.azure_client_id",
        "m365.azure_tenant_id",
        "ms-entra.azure_client_id",
        "ms-entra.azure_tenant_id",
        "zendesk.zendesk_client_id",
        "zendesk.zendesk_subdomain",
        "zoom.zoom_account_id",
        "zoom.zoom_client_id",
    ]


def test_the_claude_enterprise_stub_override_stays_out_of_the_form() -> None:
    entries = {entry.name: entry for entry in catalog.build_catalog(REPO_ROOT)}

    keys = [form_field.key for form_field in entries["claude-enterprise"].fields]

    assert "base_url" not in keys, "base_url points the connector at a development stub"


@pytest.mark.parametrize("connector", ["claude-team", "chatgpt-team", "claude-team-invoices"])
def test_a_proxy_that_the_customer_hosts_is_described_without_a_host(connector: str) -> None:
    entries = {entry.name: entry for entry in catalog.build_catalog(REPO_ROOT)}

    (proxy_url,) = (form_field for form_field in entries[connector].fields if form_field.key == "proxy_url")

    assert "://" not in (proxy_url.description or ""), f"{connector}.proxy_url names a host: {proxy_url.description}"


def free_form_sentences(description: str) -> list[str]:
    sentences = re.split(r"(?<=\.)\s+", description.strip())
    return [
        sentence for sentence in sentences if not sentence.startswith(HELP_PATTERNS) and sentence not in HELP_SENTENCES
    ]


@pytest.mark.parametrize(
    ("description", "expected"),
    [
        ("Use the format YYYY-MM-DD. Without TLS, the password travels unencrypted.", []),
        ("Without TLS, the password travels unencrypted.\nUse the format YYYY-MM-DD.\n", []),
        ("Needs access to the reports.\nCreate a token in account settings.", ["Create a token in account settings."]),
        ("If empty, Insight loads the last 7 days. Ask an administrator.", ["Ask an administrator."]),
    ],
)
def test_the_help_check_reads_each_sentence_on_its_own(description: str, expected: list[str]) -> None:
    assert free_form_sentences(description) == expected


def test_every_help_sentence_follows_one_of_the_shared_patterns() -> None:
    descriptors = sorted((REPO_ROOT / catalog.CONNECTORS_DIR).glob("*/*/descriptor.yaml"))
    connectors = [catalog.load_connector(REPO_ROOT, path) for path in descriptors]

    free_form = [
        f"{connector.descriptor.name}.{key}: {sentence}"
        for connector in connectors
        if not connector.descriptor.secret.from_connector
        for key, form_field in catalog.form_properties(connector).items()
        if form_field.description
        for sentence in free_form_sentences(form_field.description)
    ]

    assert free_form == [], (
        f"{free_form}: start each help sentence with one of {HELP_PATTERNS}, "
        f"use one of {HELP_SENTENCES}, or delete the help"
    )


def test_an_example_in_a_network_field_passes_the_check_on_write() -> None:
    refused = [
        f"{entry.name}.{form_field.key}: {address}"
        for entry in catalog.build_catalog(REPO_ROOT)
        for form_field in entry.fields
        if form_field.network
        for address in re.findall(r"\w+://[^\s/:)]+", form_field.description or "")
        if not address.startswith("https://")
    ]

    assert refused == [], "the portal refuses an address that is not https in a network field"


def test_the_pattern_of_a_url_field_accepts_a_whole_https_url() -> None:
    refused = [
        f"{entry.name}.{form_field.key}: {form_field.pattern}"
        for entry in catalog.build_catalog(REPO_ROOT)
        for form_field in entry.fields
        if form_field.network == "url" and form_field.pattern
        if not re.fullmatch(form_field.pattern, "https://host.example.test/path")
    ]

    assert refused == [], "the API and the browser match a pattern against the whole value"


@pytest.mark.parametrize(
    ("properties", "overrides", "missing"),
    [
        ({"example_url": Property(type="string")}, {}, "missing_url"),
        (
            {"git_proxy_url": Property(type="string")},
            {"platform_config": PlatformConfig(git_proxy=True)},
            "git_proxy_url",
        ),
    ],
)
def test_egress_fields_must_name_a_field_of_the_form(
    tmp_path: Path, properties: dict[str, Property], overrides: dict[str, Any], missing: str
) -> None:
    egress = {"example_url": "url", missing: "url"} if "example_url" in properties else {missing: "url"}
    write_connector(tmp_path, descriptor(egress_fields=egress, **overrides), spec(properties))

    with pytest.raises(CatalogError, match=f"egress_fields names {missing}"):
        catalog.build_catalog(tmp_path)


@pytest.mark.parametrize("missing", ["example_missing", "insight_tenant_id"])
def test_credential_route_fields_must_name_a_field_of_the_form(tmp_path: Path, missing: str) -> None:
    properties = {"example_port": Property(type="integer")}
    route = ("example_port", missing)
    write_connector(tmp_path, descriptor(credential_route_fields=route), spec(properties))

    with pytest.raises(CatalogError, match=f"credential_route_fields names {missing}"):
        catalog.build_catalog(tmp_path)


def test_an_optional_operator_field_stays_out_of_the_form(tmp_path: Path) -> None:
    properties = {"example_a": Property(type="string"), "example_cert_path": Property(type="string")}
    write_connector(tmp_path, descriptor(operator_fields=("example_cert_path",)), spec(properties))

    assert [form_field.key for form_field in only_entry(tmp_path).fields] == ["example_a"]


@pytest.mark.parametrize(
    ("required", "operator_field", "message"),
    [
        (["example_cert_path"], "example_cert_path", "operator field example_cert_path is required"),
        ([], "example_missing", "operator_fields names example_missing"),
    ],
)
def test_an_operator_field_must_be_an_optional_field_of_the_spec(
    tmp_path: Path, required: list[str], operator_field: str, message: str
) -> None:
    properties = {"example_a": Property(type="string"), "example_cert_path": Property(type="string")}
    write_connector(tmp_path, descriptor(operator_fields=(operator_field,)), spec(properties, required))

    with pytest.raises(CatalogError, match=message):
        catalog.build_catalog(tmp_path)


def test_secret_required_fields_must_be_fields_of_the_spec(tmp_path: Path) -> None:
    write_connector(
        tmp_path,
        descriptor(secret=SecretBlock(required_fields=("example_a", "example_missing"))),
        spec({"example_a": Property(type="string")}),
    )

    with pytest.raises(CatalogError, match="secret.required_fields names example_missing"):
        catalog.build_catalog(tmp_path)


def test_a_bundled_connector_is_listed_by_its_main_connector_and_has_no_entry(tmp_path: Path) -> None:
    properties = {"example_token": Property(type="string", airbyte_secret=True)}
    write_connector(tmp_path, descriptor("example"), spec(properties, ["example_token"]))
    bundled = descriptor(
        "example-extra", secret=SecretBlock(from_connector="example", required_fields=("example_token",))
    )
    write_connector(tmp_path, bundled, spec(properties, ["example_token"]))

    entries = catalog.build_catalog(tmp_path)

    assert [(entry.name, entry.bundled_connectors) for entry in entries] == [
        ("example", (catalog.BundledConnector(name="example-extra", title="Example"),))
    ]


@pytest.mark.parametrize(
    ("main_required", "bundled_spec_required", "message"),
    [
        pytest.param(
            (),
            ("example_token",),
            "required fields example_token are optional in main connector example",
            id="optional in the main form",
        ),
        pytest.param(
            ("example_token",),
            ("example_extra_id",),
            "required fields example_extra_id are not fields of main connector example",
            id="required by the bundled spec only",
        ),
    ],
)
def test_a_field_that_a_bundled_connector_requires_is_required_in_the_main_form(
    tmp_path: Path, main_required: tuple[str, ...], bundled_spec_required: tuple[str, ...], message: str
) -> None:
    write_connector(
        tmp_path, descriptor(), spec({"example_token": Property(type="string", airbyte_secret=True)}, main_required)
    )
    bundled_properties = {
        "example_token": Property(type="string", airbyte_secret=True),
        "example_extra_id": Property(type="string"),
    }
    bundled = descriptor("example-extra", secret=SecretBlock(from_connector="example"))
    write_connector(tmp_path, bundled, spec(bundled_properties, bundled_spec_required))

    with pytest.raises(CatalogError, match=message):
        catalog.build_catalog(tmp_path)


@pytest.mark.parametrize(
    "key",
    [
        "example_api_token",
        "example_password",
        "example_client_secret",
        "example_api_key",
        "password",
        "token",
        "secret",
        "key",
        "passwd",
        "Password",
        "apiKey",
        "example_apikey",
        "example-access-token",
        "github_tokens",
        "example_secrets",
        "example_passwords",
        "passphrase",
        "example_credential",
        "credentials_json",
        "session_cookie",
        "apitoken",
    ],
)
def test_a_credential_field_must_be_marked_secret(tmp_path: Path, key: str) -> None:
    write_connector(tmp_path, descriptor(), spec({key: Property(type="string")}))

    with pytest.raises(CatalogError, match=f"mark the credential fields {key} airbyte_secret"):
        catalog.build_catalog(tmp_path)

    shutil.rmtree(tmp_path / catalog.CONNECTORS_DIR)
    write_connector(tmp_path, descriptor(), spec({key: Property(type="string", airbyte_secret=True)}))
    assert only_entry(tmp_path).fields[0].secret, f"{key} should be accepted once it is secret"


def test_two_descriptors_cannot_name_one_connector(tmp_path: Path) -> None:
    first = write_connector(tmp_path, descriptor(), spec({}))
    shutil.copytree(first, first.parent.parent / "other-area" / "example")

    with pytest.raises(CatalogError, match="two descriptors name the connector example"):
        catalog.build_catalog(tmp_path)


@pytest.mark.parametrize(
    ("main_name", "main_secret", "bundled_required", "message"),
    [
        pytest.param(
            "example",
            SecretBlock(),
            ("example_token", "example_extra_id"),
            "required fields example_extra_id are not fields of main connector example",
            id="field missing from the main form",
        ),
        pytest.param(
            "example",
            SecretBlock(),
            ("insight_tenant_id",),
            "required fields insight_tenant_id are not fields of main connector example",
            id="injected field",
        ),
        pytest.param(
            "other",
            SecretBlock(),
            ("example_token",),
            "secret.from_connector names example, which has no descriptor",
            id="unknown main connector",
        ),
        pytest.param(
            "example",
            SecretBlock(from_connector="example-extra"),
            ("example_token",),
            "is also a bundled connector",
            id="main connector is bundled",
        ),
    ],
)
def test_a_bundled_connector_needs_a_main_connector_that_gives_its_required_fields(
    tmp_path: Path, main_name: str, main_secret: SecretBlock, bundled_required: tuple[str, ...], message: str
) -> None:
    properties = {"example_token": Property(type="string", airbyte_secret=True)}
    write_connector(tmp_path, descriptor(main_name, secret=main_secret), spec(properties))
    bundled = descriptor(
        "example-extra", secret=SecretBlock(from_connector="example", required_fields=bundled_required)
    )
    write_connector(tmp_path, bundled, spec({**properties, "example_extra_id": Property(type="string")}))

    with pytest.raises(CatalogError, match=message):
        catalog.build_catalog(tmp_path)


@pytest.mark.parametrize(
    ("schedule", "expected"),
    [("0 4 * * *", ("0 4 * * *",)), (["50 23 * * *", "0 9 28-31 * *"], ("50 23 * * *", "0 9 28-31 * *"))],
)
def test_an_entry_names_its_area_readme_and_default_schedule(
    tmp_path: Path, schedule: str | list[str], expected: tuple[str, ...]
) -> None:
    directory = write_connector(tmp_path, descriptor(), spec({}))
    document = yaml.safe_load((directory / "descriptor.yaml").read_text(encoding="utf-8"))
    (directory / "descriptor.yaml").write_text(yaml.safe_dump({**document, "schedule": schedule}), encoding="utf-8")
    (directory / "README.md").write_text("# Example\n", encoding="utf-8")

    entry = only_entry(tmp_path)

    assert (entry.area, entry.readme, entry.schedule) == (
        "example-area",
        "src/ingestion/connectors/example-area/example/README.md",
        expected,
    )


def test_an_entry_without_a_readme_has_no_readme_link(tmp_path: Path) -> None:
    write_connector(tmp_path, descriptor(), spec({}))

    assert only_entry(tmp_path).readme is None


def _committed_catalog(root: Path) -> Path:
    path = root / catalog.CATALOG_PATH
    path.parent.mkdir(parents=True)
    write_connector(root, descriptor(), spec({"example_a": Property(type="string", title="A")}))
    assert catalog.main(["--repo-root", str(root)]) == 0
    return path


def test_the_catalog_names_each_limit_of_a_field_and_omits_the_absent_ones(tmp_path: Path) -> None:
    properties = {
        "example_page_size": Property(type="integer", minimum=1, maximum=300),
        "example_name": Property(type="string", minLength=1, maxLength=64),
        "example_ids": Property(type="array", items=Items(type="integer"), minItems=1, maxItems=10),
    }
    write_connector(tmp_path, descriptor(), spec(properties))

    (entry,) = json.loads(catalog.render(catalog.build_catalog(tmp_path)))["connectors"]
    limit_keys = {"minimum", "maximum", "min_length", "max_length", "min_items", "max_items"}
    limits = {
        document["key"]: {key: value for key, value in document.items() if key in limit_keys}
        for document in entry["fields"]
    }

    assert limits == {
        "example_page_size": {"minimum": 1, "maximum": 300},
        "example_name": {"min_length": 1, "max_length": 64},
        "example_ids": {"min_items": 1, "max_items": 10},
    }


@pytest.mark.parametrize("limit", ["minLength", "maxLength", "minItems", "maxItems"])
def test_a_negative_length_or_item_limit_is_refused(tmp_path: Path, limit: str) -> None:
    connection = spec({"example_a": Property(type="array", items=Items(type="string"))})
    directory = write_connector(tmp_path, descriptor(), connection)
    manifest = directory / "connector.yaml"
    document = yaml.safe_load(manifest.read_text(encoding="utf-8"))
    document["spec"]["connection_specification"]["properties"]["example_a"][limit] = -1
    manifest.write_text(yaml.safe_dump(document), encoding="utf-8")

    with pytest.raises(CatalogError, match=f"example_a.{limit}: greater_than_equal"):
        catalog.build_catalog(tmp_path)


@pytest.mark.parametrize("broken", ["descriptor.yaml", "connector.yaml"])
def test_a_yaml_syntax_error_names_the_file_that_broke(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], broken: str
) -> None:
    directory = write_connector(tmp_path, descriptor(), spec({}))
    (directory / broken).write_text("name: [example\n", encoding="utf-8")

    assert catalog.main(["--check", "--repo-root", str(tmp_path)]) == 1
    assert str(directory / broken) in capsys.readouterr().err


def test_check_passes_on_the_catalog_the_generator_wrote(tmp_path: Path) -> None:
    _committed_catalog(tmp_path)

    assert catalog.main(["--check", "--repo-root", str(tmp_path)]) == 0


def test_a_version_bump_alone_leaves_the_catalog_current(tmp_path: Path) -> None:
    _committed_catalog(tmp_path)
    descriptor_path = tmp_path / catalog.CONNECTORS_DIR / "example-area/example/descriptor.yaml"
    document = yaml.safe_load(descriptor_path.read_text(encoding="utf-8"))
    descriptor_path.write_text(yaml.safe_dump({**document, "version": "1.0.1"}), encoding="utf-8")

    assert catalog.main(["--check", "--repo-root", str(tmp_path)]) == 0


@pytest.mark.parametrize(
    ("change", "message"),
    [
        pytest.param("descriptor", "connector-catalog.json is stale at line", id="changed descriptor"),
        pytest.param("crlf", "differs only in line terminators", id="CRLF line endings"),
        pytest.param("no final newline", "differs only in line terminators", id="no final newline"),
        pytest.param("missing", "connector-catalog.json is missing", id="missing catalog"),
    ],
)
def test_check_fails_on_a_stale_catalog_and_names_the_regenerate_command(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], change: str, message: str
) -> None:
    path = _committed_catalog(tmp_path)
    text = path.read_text(encoding="utf-8")
    match change:
        case "descriptor":
            descriptor_path = tmp_path / catalog.CONNECTORS_DIR / "example-area/example/descriptor.yaml"
            document = yaml.safe_load(descriptor_path.read_text(encoding="utf-8"))
            descriptor_path.write_text(yaml.safe_dump({**document, "title": "Renamed"}), encoding="utf-8")
        case "crlf":
            path.write_bytes(text.replace("\n", "\r\n").encode("utf-8"))
        case "missing":
            path.unlink()
        case _:
            path.write_text(text.rstrip("\n"), encoding="utf-8")

    assert catalog.main(["--check", "--repo-root", str(tmp_path)]) == 1
    error = capsys.readouterr().err
    assert message in error and f"Regenerate: {catalog.REGENERATE}" in error, error
