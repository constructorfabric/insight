"""Shared floor for the Insight deployed-stand test suite (`tests/stand/`).

This package holds:

* `manifest` — the typed model of the stand's self-description
  (`src/ingestion/tools/seed/manifest.json`), the only source of fixture names, capabilities
  and seeded facts.
* `stand` — where the stand is: base-URL resolution for a host-side or
  in-network runner.
* `session` — how a person proves who they are: `LoginSession` (the Keycloak
  password form) or `TokenLoginSession` (a personal API token at
  `/auth/token-login`, for a stand with no password form).
* `api` — the gateway-fronted HTTP client.
* `wait` — bounded polling for eventually-consistent state.

This package is deliberately test-framework agnostic: no pytest import, no
fixtures, no assertions. `tests/stand/conftest.py` is what turns it into a
suite, and phases 6-8 add person fixtures and browser journeys on top. Nothing
here imports from `insight_datapath` — that package seeds and clears a warehouse,
and the dependency runs the other way.
"""

from __future__ import annotations

from collections.abc import Sequence

from .api import (
    ANALYTICS_PREFIX,
    AUTHENTICATOR_PREFIX,
    CONNECTORS_PREFIX,
    GATEWAY_API_PREFIXES,
    IDENTITY_PREFIX,
    SQL_PREFIX,
    V3_PREFIX,
    ApiClient,
    ApiResponse,
    JsonValue,
    QueryParams,
    QueryValue,
    StandSession,
    analytics_path,
    authenticator_path,
    connectors_path,
    identity_path,
    v3_path,
)
from .custom_catalogue import CustomBoard, CustomCatalogue, CustomWidget
from .errors import (
    LoginNotCompletedError,
    ManifestError,
    PersonaError,
    StandConnectionError,
    StandError,
    TokenOwnerError,
)
from .manifest import (
    BOOLEAN_CAPABILITIES,
    MANIFEST_PATH,
    MANIFEST_PATH_ENV,
    SUPPORTED_GOLDEN_METRICS_VERSION,
    SUPPORTED_MANIFEST_VERSION,
    Capabilities,
    GoldenMetrics,
    GoldenTasks,
    GoldenTaskTotals,
    Manifest,
    Person,
    Realm,
    Tenants,
    default_manifest_path,
    load_manifest,
)
from .personas import (
    ADMIN_OPERATOR_FIXTURE,
    ADMIN_ROLE,
    LEAD_ROLE,
    MEMBER_ROLE,
    OTHER_TENANT_FIXTURE,
    OTHER_TENANT_OPERATOR_FIXTURE,
    OTHER_TENANT_READER_FIXTURE,
    PASSWORD_ENV,
    REALM_EXPORT_ENV,
    REALM_EXPORT_PATH,
    ROLE_TO_REALM_ROLES,
    PersonaSession,
    check_token_owner,
    expected_realm_roles,
    open_session,
    persona_password,
    realm_export_path,
    resolve_by_realm_role,
    verify_realm_roles,
)
from .scratch_identity import (
    RUN_TAG,
    SCRATCH_PREFIX,
    SCRATCH_SOURCE_ID,
    SCRATCH_SOURCE_TYPE,
    issued_names,
    scratch_name,
)
from .service_token import (
    ASSERTION_TYPE,
    IDENTITY_URL_ENV,
    KEY_PATH_ENV,
    SERVICE_NAME,
    TOKEN_URL_ENV,
    ServiceTokenSession,
    default_audience,
    default_identity_url,
    default_token_url,
    open_service_session,
)
from .session import (
    CALLBACK_PATH,
    LOGIN_PATH,
    ME_PATH,
    SESSION_COOKIE_NAME,
    TOKEN_ENV,
    TOKEN_LOGIN_PATH,
    LoginSession,
    TokenLoginSession,
    login_token,
    session_owner,
)
from .stand import (
    ARTIFACT_DIR_ENV,
    BASE_URL_ENV,
    StandEndpoint,
    artifact_dir,
    resolve_base_url,
    resolve_endpoint,
)
from .vectors import distinct_vectors, governs_vector, quality_vectors
from .wait import wait_for, wait_until

__all__: Sequence[str] = (
    "ADMIN_OPERATOR_FIXTURE",
    "ADMIN_ROLE",
    "ANALYTICS_PREFIX",
    "ARTIFACT_DIR_ENV",
    "ASSERTION_TYPE",
    "AUTHENTICATOR_PREFIX",
    "BASE_URL_ENV",
    "BOOLEAN_CAPABILITIES",
    "CALLBACK_PATH",
    "CONNECTORS_PREFIX",
    "GATEWAY_API_PREFIXES",
    "IDENTITY_PREFIX",
    "IDENTITY_URL_ENV",
    "KEY_PATH_ENV",
    "LEAD_ROLE",
    "LOGIN_PATH",
    "MANIFEST_PATH",
    "MANIFEST_PATH_ENV",
    "MEMBER_ROLE",
    "ME_PATH",
    "OTHER_TENANT_FIXTURE",
    "OTHER_TENANT_OPERATOR_FIXTURE",
    "OTHER_TENANT_READER_FIXTURE",
    "PASSWORD_ENV",
    "REALM_EXPORT_ENV",
    "REALM_EXPORT_PATH",
    "ROLE_TO_REALM_ROLES",
    "RUN_TAG",
    "SCRATCH_PREFIX",
    "SCRATCH_SOURCE_ID",
    "SCRATCH_SOURCE_TYPE",
    "SERVICE_NAME",
    "SESSION_COOKIE_NAME",
    "SQL_PREFIX",
    "SUPPORTED_GOLDEN_METRICS_VERSION",
    "SUPPORTED_MANIFEST_VERSION",
    "TOKEN_ENV",
    "TOKEN_LOGIN_PATH",
    "TOKEN_URL_ENV",
    "V3_PREFIX",
    "ApiClient",
    "ApiResponse",
    "Capabilities",
    "CustomBoard",
    "CustomCatalogue",
    "CustomWidget",
    "GoldenMetrics",
    "GoldenTaskTotals",
    "GoldenTasks",
    "JsonValue",
    "LoginNotCompletedError",
    "LoginSession",
    "Manifest",
    "ManifestError",
    "Person",
    "PersonaError",
    "PersonaSession",
    "QueryParams",
    "QueryValue",
    "Realm",
    "ServiceTokenSession",
    "StandConnectionError",
    "StandEndpoint",
    "StandError",
    "StandSession",
    "Tenants",
    "TokenLoginSession",
    "TokenOwnerError",
    "analytics_path",
    "artifact_dir",
    "authenticator_path",
    "check_token_owner",
    "connectors_path",
    "default_audience",
    "default_identity_url",
    "default_manifest_path",
    "default_token_url",
    "distinct_vectors",
    "expected_realm_roles",
    "governs_vector",
    "identity_path",
    "issued_names",
    "load_manifest",
    "login_token",
    "open_service_session",
    "open_session",
    "persona_password",
    "quality_vectors",
    "realm_export_path",
    "resolve_base_url",
    "resolve_by_realm_role",
    "resolve_endpoint",
    "scratch_name",
    "session_owner",
    "v3_path",
    "verify_realm_roles",
    "wait_for",
    "wait_until",
)
