"""Typed model of the seed manifest.

The manifest is the stand's self-description: what was seeded, who exists, what
the stand can do. `src/ingestion/tools/seed/seed.py` writes it to one place:

    src/ingestion/tools/seed/manifest.json

A reader may be told to look elsewhere — `$INSIGHT_STAND_MANIFEST`, or pytest's
`--stand-manifest` — because a runner that does not share the repo's filesystem
has to get the file from somewhere. What is NOT configurable is having one: a
run with no manifest aborts rather than falling back to a default, since a
defaulted manifest turns "this stand was never seeded" into a green suite.

The field shape mirrored here comes from the phase-3 schema document
(`out/manifest-schema.md`) field for field — nothing is invented, guessed or
renamed. Parsing is strict for the same reason: a missing or
mistyped field raises `ManifestError` rather than defaulting.

Two similarly-named things are deliberately kept apart:

* `Manifest.seeded` mirrors the manifest's own `seeded[]` — which *seed steps*
  ran (`identity`, `silver`).
* `Manifest.seeded_names` is the `fixtures{}` catalog's KEYS — the stable names
  a test declares with `@pytest.mark.requires_seed(...)`.
"""

from __future__ import annotations

import json
import os
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from types import MappingProxyType
from typing import Any, Final

from .custom_catalogue import CustomBoard, CustomCatalogue
from .errors import ManifestError

# The location the seed writes to, resolved from this file:
#   tests/lib/insight_stand/manifest.py -> ../../../
_REPO_ROOT: Final[Path] = Path(__file__).resolve().parents[3]
MANIFEST_PATH: Final[Path] = _REPO_ROOT / "src" / "ingestion" / "tools" / "seed" / "manifest.json"

# Point a runner at a manifest it can actually reach. Named the same way as
# $INSIGHT_STAND_BASE_URL and $INSIGHT_STAND_ENV_FILE in stand.py.
MANIFEST_PATH_ENV: Final[str] = "INSIGHT_STAND_MANIFEST"


def default_manifest_path(environ: Mapping[str, str] | None = None) -> Path:
    """Where to read the manifest from when the caller does not say.

    `$INSIGHT_STAND_MANIFEST` first, then the path the seed writes.

    The override earns its place in containers. `MANIFEST_PATH` is derived from
    THIS FILE's location, so in an image that holds the tree at `/tests` it
    resolves to a path with nothing above it — reproducing that arithmetic in a
    bind mount is how a seeded stand gets reported as unseeded. A containerised
    runner therefore mounts the file at a stable path and names it through this
    variable (`dev-compose.sh` uses `/stand/manifest.json`) instead of guessing
    where `parents[3]` landed.
    """
    env = os.environ if environ is None else environ
    override = (env.get(MANIFEST_PATH_ENV) or "").strip()
    return Path(override) if override else MANIFEST_PATH


# The schema revision this model was written against. A stand emitting a
# different version is a hard error, not something to parse optimistically.
SUPPORTED_MANIFEST_VERSION: Final[int] = 2

# Capability fields that answer yes/no, and so can back a `requires_*` marker.
# `idp` is excluded on purpose: it carries a value, not a yes/no.
BOOLEAN_CAPABILITIES: Final[frozenset[str]] = frozenset(
    {
        "ingestion",
        "service_principals",
        "connector_schedules",
        "connector_secrets",
        "sql_api",
        "v3_core",
        "custom_catalogue",
        "files_sharing",
        "portal_dashboards",
        "portal_metrics",
        "portal_widgets",
        "portal_datasets",
    }
)


def _require(doc: Mapping[str, Any], key: str, kind: type | tuple[type, ...], where: str) -> Any:
    if key not in doc:
        raise ManifestError(f"{where}: required field {key!r} is missing")
    value = doc[key]
    if not isinstance(value, kind):
        names = kind.__name__ if isinstance(kind, type) else "/".join(k.__name__ for k in kind)
        raise ManifestError(f"{where}: field {key!r} must be {names}, got {type(value).__name__}")
    return value


def _optional_str(doc: Mapping[str, Any], key: str, where: str) -> str | None:
    """A field the schema declares as nullable (only `team`, for the CEO)."""
    if key not in doc:
        raise ManifestError(f"{where}: required field {key!r} is missing")
    value = doc[key]
    if value is None or isinstance(value, str):
        return value
    raise ManifestError(f"{where}: field {key!r} must be str or null, got {type(value).__name__}")


def _capability(doc: Mapping[str, Any], key: str) -> bool:
    if key not in doc:
        return False
    value = doc[key]
    if not isinstance(value, bool):
        raise ManifestError(f"manifest.capabilities: field {key!r} must be bool")
    return value


@dataclass(frozen=True)
class Realm:
    """`realm` — mirrors the seeder's `keycloak_realm` output."""

    name: str
    issuer: str

    @classmethod
    def parse(cls, doc: Mapping[str, Any]) -> Realm:
        where = "manifest.realm"
        return cls(
            name=_require(doc, "name", str, where),
            # Empty when the stand did not tell the seed what its issuer is.
            # Never guessed — an empty issuer is information, not a defect.
            issuer=_require(doc, "issuer", str, where),
        )


@dataclass(frozen=True)
class Person:
    """One roster entry — a `personas[]` element or a `fixtures{}` value.

    The two carry the same seven fields, so one type covers both.
    """

    uuid: str
    email: str
    display_name: str
    team: str | None
    org_unit: str
    role: str
    realm_roles: tuple[str, ...]

    @classmethod
    def parse(cls, doc: Mapping[str, Any], where: str) -> Person:
        roles = _require(doc, "realm_roles", list, where)
        if not all(isinstance(role, str) for role in roles):
            raise ManifestError(f"{where}: every 'realm_roles' entry must be a string")
        return cls(
            uuid=_require(doc, "uuid", str, where),
            email=_require(doc, "email", str, where),
            display_name=_require(doc, "display_name", str, where),
            team=_optional_str(doc, "team", where),
            org_unit=_require(doc, "org_unit", str, where),
            role=_require(doc, "role", str, where),
            realm_roles=tuple(roles),
        )


def _v3_core(doc: Mapping[str, Any]) -> bool:
    if "v3_core" in doc:
        return _capability(doc, "v3_core")
    # A manifest older than the field: the seeder wrote the catalogue only on a
    # stand that ran insight-v3-core.
    return any(_capability(doc, key) for key in _CATALOGUE_KEYS)


_CATALOGUE_KEYS: Final[tuple[str, ...]] = (
    "custom_catalogue",
    "portal_dashboards",
    "portal_metrics",
    "portal_widgets",
    "portal_datasets",
)


@dataclass(frozen=True)
class Capabilities:
    """`capabilities` — what this stand can actually do.

    `ingestion` is false on compose: the seed writes silver/gold directly and
    no connector ever runs, so the ingestion path is not exercised. Tests that
    need it carry `@pytest.mark.requires_ingestion` and are skipped, with a
    reason, rather than failing.
    """

    ingestion: bool
    service_principals: bool
    idp: str
    connector_schedules: bool = False
    connector_secrets: bool = False
    portal_dashboards: bool = False
    portal_metrics: bool = False
    portal_widgets: bool = False
    portal_datasets: bool = False
    custom_catalogue: bool = False
    files_sharing: bool = False
    sql_api: bool = False
    v3_core: bool = False

    @classmethod
    def parse(cls, doc: Mapping[str, Any]) -> Capabilities:
        where = "manifest.capabilities"
        parsed = cls(
            ingestion=_require(doc, "ingestion", bool, where),
            # Optional: a manifest written before this field existed reports
            # False, which skips the S2S tests rather than failing to parse.
            service_principals=bool(doc.get("service_principals", False)),
            idp=_require(doc, "idp", str, where),
            connector_schedules=_capability(doc, "connector_schedules"),
            connector_secrets=_capability(doc, "connector_secrets"),
            portal_dashboards=_capability(doc, "portal_dashboards"),
            portal_metrics=_capability(doc, "portal_metrics"),
            portal_widgets=_capability(doc, "portal_widgets"),
            portal_datasets=_capability(doc, "portal_datasets"),
            custom_catalogue=_capability(doc, "custom_catalogue"),
            files_sharing=_capability(doc, "files_sharing"),
            sql_api=_capability(doc, "sql_api"),
            v3_core=_v3_core(doc),
        )
        if parsed.has("custom_catalogue") and not parsed.v3_core:
            raise ManifestError(
                f"{where}: the custom catalogue lives in insight-v3-core, but 'v3_core' is false"
            )
        return parsed

    def has(self, name: str) -> bool:
        """Answer a yes/no capability, or raise if the name is not one.

        Raising beats returning False for an unknown name: a typo in a
        capability marker's table would otherwise skip every test carrying it,
        with a reason that reads perfectly plausibly.

        `idp` is deliberately not answerable here — it is a VALUE (the
        identity source_type the login rows were seeded under, e.g.
        `keycloak`), not a yes/no, so comparing it is the caller's job.
        """
        if name not in BOOLEAN_CAPABILITIES:
            known = ", ".join(sorted(BOOLEAN_CAPABILITIES))
            raise ValueError(f"{name!r} is not a boolean capability; known: {known}")
        if name == "custom_catalogue":
            return any(
                (
                    self.custom_catalogue,
                    self.portal_dashboards,
                    self.portal_metrics,
                    self.portal_widgets,
                    self.portal_datasets,
                )
            )
        return bool(getattr(self, name))


#: The `golden_metrics` shape revision this model understands. A manifest
#: carrying a newer one parses (the field is self-versioned exactly so a bump
#: does not brick older readers) but reports its payload as absent, and a test
#: needing it skips with the version in the reason.
SUPPORTED_GOLDEN_METRICS_VERSION: Final[int] = 2


@dataclass(frozen=True)
class GoldenTaskTotals:
    """One person's expected task totals over the golden window — exact values,
    derived by the seed from its own deterministic generator plan."""

    tasks_closed: int
    bugs_fixed: int
    closed_task: int

    @classmethod
    def parse(cls, doc: Mapping[str, Any], where: str) -> GoldenTaskTotals:
        return cls(
            tasks_closed=_require(doc, "tasks_closed", int, where),
            bugs_fixed=_require(doc, "bugs_fixed", int, where),
            closed_task=_require(doc, "closed_task", int, where),
        )


@dataclass(frozen=True)
class GoldenTasks:
    """`golden_metrics.tasks` — per-person expected totals, close-date grain.

    `window` is a `from..to` ISO range: every counted close lands inside it, so
    a period query over exactly this range must answer exactly these numbers.
    """

    window: str
    per_person: Mapping[str, GoldenTaskTotals]

    @classmethod
    def parse(cls, doc: Mapping[str, Any], where: str) -> GoldenTasks:
        per_person_raw = _require(doc, "per_person", dict, where)
        per_person = {
            email: GoldenTaskTotals.parse(
                _as_mapping(entry, f"{where}.per_person[{email!r}]"),
                f"{where}.per_person[{email!r}]",
            )
            for email, entry in per_person_raw.items()
        }
        return cls(window=_require(doc, "window", str, where), per_person=per_person)


@dataclass(frozen=True)
class GoldenMetrics:
    """`golden_metrics` — expected values the seeded rows imply, exactly.

    Optional on the manifest: a stand seeded before the field existed reports
    it as None, and a test asserting golden numbers skips rather than fails.
    `tasks` is None when the document's version is newer than this reader —
    version, unlike absence, is worth naming in the skip reason.
    """

    version: int
    tasks: GoldenTasks | None

    @classmethod
    def parse(cls, doc: Mapping[str, Any], where: str) -> GoldenMetrics:
        version = _require(doc, "version", int, where)
        if version != SUPPORTED_GOLDEN_METRICS_VERSION:
            return cls(version=version, tasks=None)
        tasks = GoldenTasks.parse(
            _as_mapping(_require(doc, "tasks", dict, where), f"{where}.tasks"),
            f"{where}.tasks",
        )
        return cls(version=version, tasks=tasks)


@dataclass(frozen=True)
class Tenants:
    """Every tenant the stand seeded, named.

    `other` holds two callers and the twins. `other_tenant_lead` has no role and
    must be refused. `other_tenant_reader` is the lead above every twin. A twin
    has the email and the connector sources of a demo person, but its own
    person ID and activity. `twins` maps a fixture name to the person ID of its
    twin. `twin_golden_metrics` holds the twins' own expected totals.

    `leads` maps the fixture name of each lead tenant's one lead to its tenant.
    A data-path module seeds and reads under a lead tenant of its own.
    `operators` maps the fixture name of each lead tenant's admin operator to its
    tenant. The operator makes the module's account bindings in that tenant.

    All are optional. A stand seeded without the second tenant reports them as
    None or empty, and a test that needs them declares `requires_seed`.
    """

    default: str
    other: str | None
    twins: Mapping[str, str]
    twin_golden_metrics: GoldenMetrics | None
    leads: Mapping[str, str] = MappingProxyType({})
    operators: Mapping[str, str] = MappingProxyType({})

    def operator_of(self, tenant: str) -> str | None:
        """The fixture name of the admin operator of a lead tenant, or None."""
        return next((name for name, owner in self.operators.items() if owner == tenant), None)

    @classmethod
    def parse(cls, doc: Mapping[str, Any], fallback: str, where: str) -> Tenants:
        other = doc.get("other")
        if other is not None and not isinstance(other, str):
            raise ManifestError(f"{where}.other: must be a string, got {type(other).__name__}")
        twins = _as_mapping(doc.get("twins") or {}, f"{where}.twins")
        for name, person_id in twins.items():
            if not isinstance(person_id, str):
                raise ManifestError(f"{where}.twins.{name}: must be a string")
        leads = _as_mapping(doc.get("leads") or {}, f"{where}.leads")
        for name, tenant in leads.items():
            if not isinstance(tenant, str):
                raise ManifestError(f"{where}.leads.{name}: must be a string")
        operators = _as_mapping(doc.get("operators") or {}, f"{where}.operators")
        for name, tenant in operators.items():
            if not isinstance(tenant, str):
                raise ManifestError(f"{where}.operators.{name}: must be a string")
        golden = doc.get("twin_golden_metrics")
        return cls(
            default=str(doc.get("default") or fallback),
            other=other,
            twins=MappingProxyType(dict(twins)),
            twin_golden_metrics=None
            if golden is None
            else GoldenMetrics.parse(
                _as_mapping(golden, f"{where}.twin_golden_metrics"),
                f"{where}.twin_golden_metrics",
            ),
            leads=MappingProxyType(dict(leads)),
            operators=MappingProxyType(dict(operators)),
        )


@dataclass(frozen=True)
class Manifest:
    """The whole document, field for field."""

    manifest_version: int
    tenant: str
    tenants: Tenants
    realm: Realm
    personas: tuple[Person, ...]
    service_urls: Mapping[str, str]
    fixtures: Mapping[str, Person]
    capabilities: Capabilities
    seed_revision: str
    data_window: str
    anchor_date: str
    golden_metrics: GoldenMetrics | None
    custom_catalogue: CustomCatalogue | None
    seeded: tuple[str, ...]
    source_path: Path

    @classmethod
    def load(cls, path: Path | None = None) -> Manifest:
        """Read and parse the manifest, or raise `ManifestError`.

        Most specific first: an explicit `path`, then `$INSIGHT_STAND_MANIFEST`,
        then the path the seed writes. Whichever wins is carried on the parsed
        manifest as `source_path`, so every message about the stand can name the
        document it read.
        """
        target = Path(path) if path is not None else default_manifest_path()
        try:
            raw = target.read_text(encoding="utf-8")
        except FileNotFoundError as exc:
            raise ManifestError(
                f"no seed manifest at {target} — the stand is not seeded.\n"
                "Bring it up and seed it with:  ./dev-compose.sh test-stand up"
            ) from exc
        except OSError as exc:
            raise ManifestError(f"cannot read seed manifest at {target}: {exc}") from exc

        try:
            doc = json.loads(raw)
        except json.JSONDecodeError as exc:
            raise ManifestError(f"seed manifest at {target} is not valid JSON: {exc}") from exc
        if not isinstance(doc, dict):
            raise ManifestError(
                f"seed manifest at {target} must be a JSON object, got {type(doc).__name__}"
            )
        return cls.parse(doc, source_path=target)

    @classmethod
    def parse(cls, doc: Mapping[str, Any], *, source_path: Path) -> Manifest:
        where = "manifest"
        version = _require(doc, "manifest_version", int, where)
        if version != SUPPORTED_MANIFEST_VERSION:
            raise ManifestError(
                f"{source_path}: manifest_version {version} is not supported "
                f"(this suite understands {SUPPORTED_MANIFEST_VERSION}). "
                "Re-seed the stand, or update insight_stand.manifest."
            )

        personas_raw = _require(doc, "personas", list, where)
        personas = tuple(
            Person.parse(_as_mapping(entry, f"{where}.personas[{i}]"), f"{where}.personas[{i}]")
            for i, entry in enumerate(personas_raw)
        )

        fixtures_raw = _require(doc, "fixtures", dict, where)
        fixtures = {
            name: Person.parse(
                _as_mapping(entry, f"{where}.fixtures[{name!r}]"), f"{where}.fixtures[{name!r}]"
            )
            for name, entry in fixtures_raw.items()
        }

        urls_raw = _require(doc, "service_urls", dict, where)
        if not all(isinstance(k, str) and isinstance(v, str) for k, v in urls_raw.items()):
            raise ManifestError(f"{where}.service_urls: every key and value must be a string")

        seeded_raw = _require(doc, "seeded", list, where)
        if not all(isinstance(step, str) for step in seeded_raw):
            raise ManifestError(f"{where}.seeded: every entry must be a string")

        tenant = _require(doc, "tenant", str, where)
        return cls(
            manifest_version=version,
            tenant=tenant,
            # Optional, unlike every field above: a manifest written before the
            # second tenant existed still parses, and reports `other` as absent.
            tenants=Tenants.parse(
                _as_mapping(doc.get("tenants") or {}, f"{where}.tenants"),
                tenant,
                f"{where}.tenants",
            ),
            realm=Realm.parse(_as_mapping(_require(doc, "realm", dict, where), f"{where}.realm")),
            personas=personas,
            service_urls=dict(urls_raw),
            fixtures=fixtures,
            capabilities=Capabilities.parse(
                _as_mapping(_require(doc, "capabilities", dict, where), f"{where}.capabilities")
            ),
            seed_revision=_require(doc, "seed_revision", str, where),
            data_window=_require(doc, "data_window", str, where),
            anchor_date=_require(doc, "anchor_date", str, where),
            # Optional like `tenants`: a manifest written before golden metrics
            # existed still parses, and reports them as absent.
            golden_metrics=(
                None
                if doc.get("golden_metrics") is None
                else GoldenMetrics.parse(
                    _as_mapping(doc["golden_metrics"], f"{where}.golden_metrics"),
                    f"{where}.golden_metrics",
                )
            ),
            # Optional: a stand without the custom catalogue reports it as None.
            custom_catalogue=(
                None
                if doc.get("custom_catalogue") is None
                else CustomCatalogue.parse(
                    _as_mapping(doc["custom_catalogue"], f"{where}.custom_catalogue"),
                    f"{where}.custom_catalogue",
                )
            ),
            seeded=tuple(seeded_raw),
            source_path=source_path,
        )

    @property
    def seeded_names(self) -> frozenset[str]:
        """Names `@pytest.mark.requires_seed(...)` may declare.

        The `fixtures{}` catalog's keys — stable, role-shaped contracts
        (`dev_lead`, `ceo`, `development_ic`, ...) that survive roster churn.
        NOT the same as `Manifest.seeded`, which lists the seed STEPS that ran.
        """
        return frozenset(self.fixtures)

    def fixture(self, name: str) -> Person:
        """Resolve one catalog entry, or fail naming what is available."""
        try:
            return self.fixtures[name]
        except KeyError:
            available = ", ".join(sorted(self.fixtures)) or "<none>"
            raise ManifestError(
                f"no fixture {name!r} in {self.source_path}; available: {available}"
            ) from None

    def custom_board(self, key: str) -> CustomBoard:
        """One seeded dashboard by its key, or fail naming why there is none."""
        if self.custom_catalogue is None:
            raise ManifestError(f"{self.source_path} declares no custom catalogue")
        return self.custom_catalogue.board(key)

    def has_capability(self, name: str) -> bool:
        """Capability lookup for the `requires_*` capability markers."""
        return self.capabilities.has(name)

    @property
    def persona_emails(self) -> frozenset[str]:
        return frozenset(person.email for person in self.personas)

    @property
    def internal_gateway_url(self) -> str:
        """The gateway address as seen from ANOTHER CONTAINER on the compose
        network — never a host port.

        Phase 7's browser runner joins that network and should pass this value
        as `INSIGHT_STAND_BASE_URL`. A host-side pytest run must NOT use it;
        see `insight_stand.stand.resolve_base_url`.
        """
        try:
            return self.service_urls["gateway"]
        except KeyError:
            raise ManifestError(
                f"{self.source_path}: service_urls has no 'gateway' entry"
            ) from None


def _as_mapping(value: Any, where: str) -> Mapping[str, Any]:
    if not isinstance(value, Mapping):
        raise ManifestError(f"{where}: must be an object, got {type(value).__name__}")
    return value


def load_manifest(path: Path | None = None) -> Manifest:
    """Module-level convenience wrapper over `Manifest.load`."""
    return Manifest.load(path)


__all__: Sequence[str] = (
    "BOOLEAN_CAPABILITIES",
    "MANIFEST_PATH",
    "MANIFEST_PATH_ENV",
    "SUPPORTED_GOLDEN_METRICS_VERSION",
    "SUPPORTED_MANIFEST_VERSION",
    "Capabilities",
    "GoldenMetrics",
    "GoldenTaskTotals",
    "GoldenTasks",
    "Manifest",
    "Person",
    "Realm",
    "Tenants",
    "default_manifest_path",
    "load_manifest",
)
