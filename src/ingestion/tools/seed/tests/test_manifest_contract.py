"""The manifest this package produces is the one the stand suite can parse.

The shape is stated twice: `insight_seed.manifest.Manifest` here, and the
frozen dataclasses in `tests/lib/insight_stand/manifest.py` the stand suite
parses with. Nothing else makes the two meet, so a field added or retyped on
one side shows up as a `ManifestError` in a stand run rather than at build
time. These tests are where they meet.

Read the other tree rather than depend on it: the stand library is a separate
project and the seed image ships none of it — which is a skip, not an error.

Run against the installed package (see the README's develop section):

    uv run --extra dev pytest tests
"""

from __future__ import annotations

import importlib.util
import json
import pathlib
import sys
import types
from typing import Any

import pytest

from insight_seed import config, golden_metrics, manifest

_EMAIL = "dev@company.nonpresent"
_TENANT = "00000000-df51-5b42-9538-d2b56b7ee953"


def _find_upwards(*parts: str) -> pathlib.Path | None:
    for parent in pathlib.Path(__file__).resolve().parents:
        candidate = parent.joinpath(*parts)
        if candidate.is_file():
            return candidate
        if (parent / ".git").exists():
            break
    return None


def _load_stand_reader() -> Any:
    """`insight_stand.manifest`, loaded without running its package `__init__`.

    WORKAROUND: importing the package executes `api.py`, which needs httpx and
    pydantic — dependencies of that project, not of this one.
    """
    reader = _find_upwards("tests", "lib", "insight_stand", "manifest.py")
    if reader is None:
        pytest.skip("tests/lib/insight_stand/manifest.py is not in this tree")

    package = "_insight_stand_contract"
    if package not in sys.modules:
        shim = types.ModuleType(package)
        shim.__path__ = [str(reader.parent)]
        sys.modules[package] = shim
        try:
            for name in ("errors", "custom_catalogue", "manifest"):
                spec = importlib.util.spec_from_file_location(
                    f"{package}.{name}", reader.parent / f"{name}.py"
                )
                if spec is None or spec.loader is None:
                    raise ImportError(f"cannot load {name}.py from the stand library")
                module = importlib.util.module_from_spec(spec)
                sys.modules[spec.name] = module
                spec.loader.exec_module(module)
        except Exception:
            # SAFETY: leave nothing half-registered, or the next caller gets a
            # KeyError from this shim instead of the failure that caused it.
            for key in (
                package,
                f"{package}.errors",
                f"{package}.custom_catalogue",
                f"{package}.manifest",
            ):
                sys.modules.pop(key, None)
            raise
    return sys.modules[f"{package}.manifest"]


def _env(headcount: str | None = None) -> dict[str, str]:
    env = {
        "DEV_USER_EMAIL": _EMAIL,
        "TENANT_DEFAULT_ID": _TENANT,
        "SEED_ANCHOR_DATE": "2026-06-30",
        "SEED_DAYS": "60",
        config.CROSS_TENANT_FIXTURE_ENV: "1",
    }
    if headcount is not None:
        env[config.ORG_HEADCOUNT_ENV] = headcount
    return env


def test_the_declared_model_is_the_document_that_is_built() -> None:
    """A TypedDict mypy accepts can still not be the dict the code returns."""
    doc = manifest.build_manifest(_env())

    assert set(doc) == set(manifest.Manifest.__annotations__)
    persona_fields = set(manifest.PersonaEntry.__annotations__)
    assert set(doc["personas"][0]) == persona_fields, "persona drifted from PersonaEntry"
    assert set(next(iter(doc["fixtures"].values()))) == persona_fields, "fixture ref drifted"
    # Spelled out rather than looped: a TypedDict is only indexable by literal.
    assert set(doc["capabilities"]) == set(manifest.Capabilities.__annotations__)
    assert set(doc["realm"]) == set(manifest.RealmRef.__annotations__)
    assert set(doc["tenants"]) == set(manifest.TenantRefs.__annotations__)
    assert set(doc["golden_metrics"]) == set(golden_metrics.GoldenMetricsDoc.__annotations__)


@pytest.mark.parametrize("headcount", [None, "250"])
def test_the_stand_suite_parses_what_this_package_produces(headcount: str | None) -> None:
    """Through JSON, because that is how the document reaches the suite."""
    reader = _load_stand_reader()
    doc = json.loads(json.dumps(manifest.build_manifest(_env(headcount))))

    parsed = reader.Manifest.parse(doc, source_path=pathlib.Path("contract-test"))

    assert parsed.manifest_version == manifest.MANIFEST_VERSION
    assert len(parsed.personas) == len(doc["personas"])
    assert parsed.fixtures.keys() == doc["fixtures"].keys()
    assert parsed.golden_metrics is not None
    assert parsed.golden_metrics.tasks is not None, (
        "the reader treats this package's golden_metrics version as unknown — "
        "bump SUPPORTED_GOLDEN_METRICS_VERSION with GOLDEN_METRICS_VERSION"
    )
    assert parsed.golden_metrics.tasks.per_person.keys() == (
        doc["golden_metrics"]["tasks"]["per_person"].keys()
    )


@pytest.mark.parametrize(
    ("flag", "expected"),
    [("1", True), ("true", True), ("0", False), ("false", False), (None, False)],
)
def test_the_suite_sees_connector_schedules_only_when_the_flag_declares_them(
    flag: str | None, expected: bool
) -> None:
    reader = _load_stand_reader()
    env = _env()
    if flag is not None:
        env[config.CONNECTOR_SCHEDULES_ENV] = flag
    doc = json.loads(json.dumps(manifest.build_manifest(env)))

    parsed = reader.Manifest.parse(doc, source_path=pathlib.Path("contract-test"))

    assert doc["capabilities"]["connector_schedules"] is expected, f"flag={flag!r}"
    assert parsed.has_capability("connector_schedules") is expected, f"flag={flag!r}"


@pytest.mark.parametrize(
    ("flag", "expected"),
    [("true", True), ("false", False), ("1", True), ("", False), (None, False)],
)
def test_the_suite_sees_the_sql_api_only_when_the_flag_enables_it(
    flag: str | None, expected: bool
) -> None:
    reader = _load_stand_reader()
    env = _env()
    if flag is not None:
        env["SQL_API_ENABLED"] = flag
    doc = json.loads(json.dumps(manifest.build_manifest(env)))

    parsed = reader.Manifest.parse(doc, source_path=pathlib.Path("contract-test"))

    assert doc["capabilities"]["sql_api"] is expected, f"flag={flag!r}"
    assert parsed.has_capability("sql_api") is expected, f"flag={flag!r}"


_CATALOGUE_CAPABILITIES = (
    "custom_catalogue",
    "portal_dashboards",
    "portal_metrics",
    "portal_widgets",
    "portal_datasets",
)


@pytest.mark.parametrize(
    ("database", "expected"), [("insight_v3", True), ("", False), (None, False)]
)
def test_the_suite_sees_the_custom_catalogue_only_when_the_seed_writes_it(
    database: str | None, expected: bool
) -> None:
    reader = _load_stand_reader()
    env = _env()
    env[config.V3_CORE_ENV] = "1"
    if database is not None:
        env[config.CUSTOM_CATALOGUE_DB_ENV] = database
    doc = json.loads(json.dumps(manifest.build_manifest(env)))

    parsed = reader.Manifest.parse(doc, source_path=pathlib.Path("contract-test"))

    for capability in _CATALOGUE_CAPABILITIES:
        assert doc["capabilities"][capability] is expected, f"{capability}, database={database!r}"
        assert parsed.has_capability(capability) is expected, f"{capability}, database={database!r}"
    assert (parsed.custom_catalogue is not None) is expected, f"database={database!r}"


@pytest.mark.parametrize(
    ("flag", "expected"),
    [("1", True), ("true", True), ("0", False), ("false", False), (None, False)],
)
def test_the_suite_sees_insight_v3_core_only_when_the_flag_declares_it(
    flag: str | None, expected: bool
) -> None:
    reader = _load_stand_reader()
    env = _env()
    if flag is not None:
        env[config.V3_CORE_ENV] = flag
    doc = json.loads(json.dumps(manifest.build_manifest(env)))

    parsed = reader.Manifest.parse(doc, source_path=pathlib.Path("contract-test"))

    assert doc["capabilities"]["v3_core"] is expected, f"flag={flag!r}"
    assert parsed.has_capability("v3_core") is expected, f"flag={flag!r}"


@pytest.mark.parametrize("flag", ["0", None])
def test_a_catalogue_database_without_insight_v3_core_is_refused(flag: str | None) -> None:
    env = {**_env(), config.CUSTOM_CATALOGUE_DB_ENV: "insight_v3"}
    if flag is not None:
        env[config.V3_CORE_ENV] = flag

    with pytest.raises(config.EnvContractError):
        manifest.build_manifest(env)


@pytest.mark.parametrize("capability", _CATALOGUE_CAPABILITIES)
def test_the_suite_refuses_a_catalogue_capability_without_insight_v3_core(capability: str) -> None:
    reader = _load_stand_reader()
    doc = json.loads(json.dumps(manifest.build_manifest(_env())))
    doc["capabilities"][capability] = True

    with pytest.raises(reader.ManifestError, match="v3_core"):
        reader.Manifest.parse(doc, source_path=pathlib.Path("contract-test"))


@pytest.mark.parametrize(("catalogue", "expected"), [(True, True), (False, False)])
def test_a_manifest_older_than_v3_core_infers_it_from_the_catalogue(
    catalogue: bool, expected: bool
) -> None:
    reader = _load_stand_reader()
    env = {**_env(), config.V3_CORE_ENV: "1"}
    if catalogue:
        env[config.CUSTOM_CATALOGUE_DB_ENV] = "insight_v3"
    doc = json.loads(json.dumps(manifest.build_manifest(env)))
    del doc["capabilities"]["v3_core"]

    parsed = reader.Manifest.parse(doc, source_path=pathlib.Path("contract-test"))

    assert parsed.has_capability("v3_core") is expected, f"catalogue={catalogue}"


def test_the_suite_reads_every_seeded_board_and_its_failing_widgets() -> None:
    reader = _load_stand_reader()
    env = {**_env(), config.V3_CORE_ENV: "1", config.CUSTOM_CATALOGUE_DB_ENV: "insight_v3"}
    doc = json.loads(json.dumps(manifest.build_manifest(env)))

    parsed = reader.Manifest.parse(doc, source_path=pathlib.Path("contract-test"))

    assert parsed.custom_catalogue is not None
    assert parsed.custom_catalogue.dashboards.keys() == doc["custom_catalogue"]["dashboards"].keys()
    failing = parsed.custom_board("failing_widget")
    assert failing.failing_widgets, "the failing-widget board names no failing widget"
    assert failing.working_widgets, "the failing-widget board has no working widget beside it"


def test_the_suite_reads_the_percent_and_duration_columns_of_every_seeded_widget() -> None:
    reader = _load_stand_reader()
    env = {**_env(), config.V3_CORE_ENV: "1", config.CUSTOM_CATALOGUE_DB_ENV: "insight_v3"}
    doc = json.loads(json.dumps(manifest.build_manifest(env)))

    parsed = reader.Manifest.parse(doc, source_path=pathlib.Path("contract-test"))

    for key, board in doc["custom_catalogue"]["dashboards"].items():
        widgets = parsed.custom_board(key).widgets
        for written, read in zip(board["widgets"], widgets, strict=True):
            assert read.percents == frozenset(written["percents"]), written["id"]
            assert read.units == written["units"], written["id"]


def test_both_sides_agree_on_the_supported_version() -> None:
    reader = _load_stand_reader()

    assert manifest.MANIFEST_VERSION == reader.SUPPORTED_MANIFEST_VERSION


#: The published field set. Changing or retyping an existing field is a wire
#: change: bump MANIFEST_VERSION and SUPPORTED_MANIFEST_VERSION together, or
#: readers built against the old set parse a document that no longer matches
#: it. A purely ADDITIVE field the reader treats as optional (`golden_metrics`)
#: keeps the version — bumping it would refuse every manifest already written.
_PUBLISHED_FIELDS = (
    "manifest_version",
    "tenant",
    "tenants",
    "realm",
    "personas",
    "service_urls",
    "fixtures",
    "capabilities",
    "seed_revision",
    "data_window",
    "anchor_date",
    "golden_metrics",
    "custom_catalogue",
    "seeded",
)


def test_the_published_field_set_has_not_changed_without_a_version_bump() -> None:
    """The version gate is coarse: it fires on a bump, not on a silent change."""
    assert tuple(manifest.Manifest.__annotations__) == _PUBLISHED_FIELDS
