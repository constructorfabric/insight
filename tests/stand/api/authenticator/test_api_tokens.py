"""`/v1/api-tokens` — an admin's own personal API tokens, and what they open.

    GET  /v1/api-tokens                     200 · 400 cursor/$filter · 403
    POST /v1/api-tokens                     201 · 400 label/lifetime_days/scopes · 422 · 403
    GET  /v1/api-tokens/{token_id}          200 · 404 · 403
    POST /v1/api-tokens/{token_id}/revoke   204 · 403
    POST /api/sql/query                     200 · 401 revoked or unknown · 403 scope
    GET  /api/v3/v1/dashboards              200 · 401 revoked or unknown · 403 scope

A personal token is a bearer credential for the SQL API and the v3 API that outlives the
session that made it. Each token reaches only the surfaces its scopes name.
The deployed path matters twice: the admin gate reads the
identity role through the gateway JWT, and a revoke must reach the gateway's
token cache, which only a real gateway has. A regression here either hands a
token to a caller without the admin role or leaves a revoked token working.

Every token belongs to its creator. No request names a holder, so the tokens in
this module are made by the admin operator for itself. The stand seeds one
admin, so the refusal of another admin's token stays with the service's own
tests.
"""

from __future__ import annotations

import os
import re
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path
from typing import Final

import pytest
from insight_stand import (
    ApiClient,
    ApiResponse,
    JsonValue,
    PersonaSession,
    authenticator_path,
    v3_path,
    wait_until,
)
from insight_stand.stand import candidate_env_files, parse_env_file
from pydantic import BaseModel

from .. import scratch
from ..operations import AUTHENTICATOR_OPERATIONS, Operation
from ..schemas import (
    ApiTokenEntry,
    ApiTokenPage,
    CreatedApiToken,
    ProblemDocument,
    RevokeReason,
    TokenScope,
)

_REPO_ROOT = Path(__file__).resolve().parents[4]
TOKENS: Final[str] = authenticator_path("/v1/api-tokens")
SQL_QUERY: Final[str] = "/api/sql/query"
READ_ONLY_QUERY: Final[str] = "SELECT 1 AS one"
REVOCATION_DEADLINE_S: Final[float] = 35.0
MAX_PAGES: Final[int] = 200
TOKEN_SHAPE: Final[re.Pattern[str]] = re.compile(r"iapi_v1_([0-9a-f]{32})\.[A-Za-z0-9_-]{43}")
GEARS_PAGE_LIMIT_MAX: Final[int] = 1000
UNKNOWN_TOKEN: Final[str] = "iapi_v1_" + "0" * 32 + "." + "A" * 43
ALL_SCOPES: Final[tuple[TokenScope, ...]] = tuple(TokenScope)


def _token_path(token_id: str) -> str:
    return authenticator_path(f"/v1/api-tokens/{token_id}")


def _revoke_path(token_id: str) -> str:
    return authenticator_path(f"/v1/api-tokens/{token_id}/revoke")


def _create_body(
    label: str, lifetime_days: int = 1, scopes: tuple[TokenScope, ...] = ALL_SCOPES
) -> dict[str, JsonValue]:
    return {
        "label": label,
        "lifetime_days": lifetime_days,
        "scopes": [scope.value for scope in scopes],
    }


def _revoke_body(reason: RevokeReason = RevokeReason.no_longer_needed) -> dict[str, JsonValue]:
    return {"reason": reason.value}


def _create(
    client: ApiClient,
    label: str,
    lifetime_days: int = 1,
    scopes: tuple[TokenScope, ...] = ALL_SCOPES,
) -> CreatedApiToken:
    created = client.post(TOKENS, json_body=_create_body(label, lifetime_days, scopes))
    assert created.status_code == 201, f"create: {created.status_code} {created.text[:300]}"
    token = created.parse(CreatedApiToken)
    scratch.track(TOKENS, "token_id", token.token_id)
    return token


def _revoke(client: ApiClient, token_id: str, reason: RevokeReason) -> ApiResponse:
    return client.post(_revoke_path(token_id), json_body=_revoke_body(reason))


def _release(client: ApiClient, token_id: str) -> None:
    """Teardown revoke, unchecked: a revoke-case test already deleted its token."""
    _revoke(client, token_id, RevokeReason.no_longer_needed)


def _listed(client: ApiClient) -> list[ApiTokenEntry]:
    response = client.get(TOKENS, params={"limit": str(GEARS_PAGE_LIMIT_MAX)})
    assert response.status_code == 200, f"list: {response.status_code} {response.text[:300]}"
    return response.parse(ApiTokenPage).items


def _problem(response: ApiResponse, status: int, what: str) -> ProblemDocument:
    assert response.status_code == status, (
        f"{what} answered {response.status_code}, expected {status}: {response.text[:300]}"
    )
    problem = response.parse(ProblemDocument)
    assert problem.status == status
    return problem


def _violated_fields(problem: ProblemDocument) -> set[str]:
    violations = problem.context.get("field_violations")
    assert isinstance(violations, list), f"no field_violations to act on: {problem.context}"
    return {str(entry.get("field")) for entry in violations if isinstance(entry, dict)}


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_an_admin_creates_reads_lists_and_deletes_an_own_token(
    admin_operator_session: PersonaSession,
) -> None:
    client = admin_operator_session.client
    label = scratch.scratch_name("api-token")

    scopes = (TokenScope.v3_api, TokenScope.sql_read)
    token = _create(client, f"  {label}  ", lifetime_days=30, scopes=scopes)
    try:
        shape = TOKEN_SHAPE.fullmatch(token.token)
        assert shape is not None, "the token does not have the iapi_v1_<key id>.<secret> shape"
        assert shape.group(1) == token.token_id.replace("-", "")
        assert token.hint == f"{token.token[:14]}******{token.token[-4:]}"
        assert token.label == label, "the label was not trimmed"
        assert set(token.scopes) == set(scopes), f"scopes: {token.scopes}"

        read = client.get(_token_path(token.token_id))
        assert read.status_code == 200, f"get: {read.status_code} {read.text[:300]}"
        entry = read.parse(ApiTokenEntry)
        assert (entry.label, entry.hint) == (label, token.hint)
        assert set(entry.scopes) == set(scopes), f"read scopes: {entry.scopes}"
        assert (entry.created_at, entry.expires_at) == (token.created_at, token.expires_at)

        assert entry in _listed(client), "the created token is not listed as it reads"
        listing = client.get(TOKENS).text
        assert token.token not in listing, "the list carries the token itself"

        revoked = _revoke(client, token.token_id, RevokeReason.superseded)
        assert revoked.status_code == 204, f"revoke: {revoked.status_code} {revoked.text[:300]}"

        assert token.token_id not in {e.token_id for e in _listed(client)}, (
            "a revoked token is still listed"
        )
        _problem(client.get(_token_path(token.token_id)), 404, "a read of a revoked token")
    finally:
        _release(client, token.token_id)


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_a_second_revoke_of_one_token_also_answers_204(
    admin_operator_session: PersonaSession,
) -> None:
    client = admin_operator_session.client
    token = _create(client, scratch.scratch_name("api-token"))
    try:
        first = _revoke(client, token.token_id, RevokeReason.key_compromise)
        assert first.status_code == 204, f"revoke: {first.status_code} {first.text[:300]}"

        second = _revoke(client, token.token_id, RevokeReason.no_longer_needed)
        assert second.status_code == 204, f"second revoke: {second.status_code} {second.text[:300]}"
        _problem(client.get(_token_path(token.token_id)), 404, "a read of a revoked token")
    finally:
        _release(client, token.token_id)


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_one_admin_may_give_two_tokens_the_same_label(
    admin_operator_session: PersonaSession,
) -> None:
    client = admin_operator_session.client
    label = scratch.scratch_name("api-token")
    first = _create(client, label)
    second: CreatedApiToken | None = None
    try:
        second = _create(client, label)

        assert second.token_id != first.token_id
        listed = {entry.token_id for entry in _listed(client) if entry.label == label}
        assert listed == {first.token_id, second.token_id}, f"listed: {listed}"
    finally:
        _release(client, first.token_id)
        if second is not None:
            _release(client, second.token_id)


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_the_list_pages_newest_first_through_the_gears_cursor(
    admin_operator_session: PersonaSession,
) -> None:
    client = admin_operator_session.client
    older = _create(client, scratch.scratch_name("api-token"))
    newer: CreatedApiToken | None = None
    try:
        newer = _create(client, scratch.scratch_name("api-token"))

        seen: list[str] = []
        cursor: str | None = None
        for _ in range(MAX_PAGES):
            params = {"$top": "1"} if cursor is None else {"$top": "1", "$skiptoken": cursor}
            response = client.get(TOKENS, params=params)
            assert response.status_code == 200, (
                f"page {len(seen)}: {response.status_code} {response.text[:300]}"
            )
            page = response.parse(ApiTokenPage)
            assert len(page.items) <= 1, f"$top=1 answered {len(page.items)} items"
            assert page.page_info.limit == 1, f"page_info: {page.page_info}"
            seen.extend(entry.token_id for entry in page.items)
            cursor = page.page_info.next_cursor
            if cursor is None:
                break
        else:
            pytest.fail(f"the list did not end within {MAX_PAGES} pages of one token")

        assert len(seen) == len(set(seen)), f"a token appeared on two pages: {seen}"
        assert newer.token_id in seen and older.token_id in seen, (
            f"paging lost a created token: {seen}"
        )
        assert seen.index(newer.token_id) < seen.index(older.token_id), (
            "the list is not newest first"
        )
    finally:
        _release(client, older.token_id)
        if newer is not None:
            _release(client, newer.token_id)


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_a_page_without_a_size_gets_the_gears_maximum(
    admin_operator_session: PersonaSession,
) -> None:
    response = admin_operator_session.client.get(TOKENS)

    assert response.status_code == 200, f"list: {response.status_code} {response.text[:300]}"
    assert response.parse(ApiTokenPage).page_info.limit == GEARS_PAGE_LIMIT_MAX


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
@pytest.mark.parametrize(
    ("params", "field"),
    [
        ({"cursor": "!!"}, "cursor"),
        ({"$skiptoken": "!!"}, "cursor"),
        ({"$filter": "label eq 'x'"}, "$filter"),
        ({"limit": "0"}, "limit"),
        ({"$top": str(GEARS_PAGE_LIMIT_MAX + 1)}, "limit"),
    ],
    ids=[
        "cursor-not-base64",
        "skiptoken-not-base64",
        "filter-unsupported",
        "limit-0",
        "top-over-max",
    ],
)
def test_a_list_request_outside_the_page_contract_is_refused(
    admin_operator_session: PersonaSession, params: dict[str, str], field: str
) -> None:
    response = admin_operator_session.client.get(TOKENS, params=params)

    problem = _problem(response, 400, f"list with {params}")
    assert field in _violated_fields(problem), f"should name {field}: {problem.context}"


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
@pytest.mark.parametrize(
    ("body", "status", "field"),
    [
        ({"label": "   ", "lifetime_days": 1, "scopes": ["sql:read"]}, 400, "label"),
        ({"label": "x" * 256, "lifetime_days": 1, "scopes": ["sql:read"]}, 400, "label"),
        (
            {"label": "stand-scratch-refused", "lifetime_days": 0, "scopes": ["sql:read"]},
            400,
            "lifetime_days",
        ),
        (
            {"label": "stand-scratch-refused", "lifetime_days": 366, "scopes": ["sql:read"]},
            400,
            "lifetime_days",
        ),
        ({"label": "stand-scratch-refused", "lifetime_days": 1, "scopes": []}, 400, "scopes"),
        (
            {"label": "stand-scratch-refused", "lifetime_days": 1, "scopes": ["sql:write"]},
            400,
            "scopes",
        ),
        ({"label": "stand-scratch-refused", "lifetime_days": 1}, 422, None),
        ({"label": "stand-scratch-refused", "scopes": ["sql:read"]}, 422, None),
        (
            {
                "label": "stand-scratch-refused",
                "lifetime_days": 1,
                "scopes": ["sql:read"],
                "person_id": scratch.UNKNOWN_ID,
            },
            422,
            None,
        ),
    ],
    ids=[
        "blank-label",
        "label-too-long",
        "lifetime-0",
        "lifetime-366",
        "scopes-empty",
        "scope-unknown",
        "scopes-missing",
        "lifetime-missing",
        "person-id-named",
    ],
)
def test_a_create_request_outside_the_body_contract_is_refused(
    admin_operator_session: PersonaSession,
    body: dict[str, JsonValue],
    status: int,
    field: str | None,
) -> None:
    response = admin_operator_session.client.post(TOKENS, json_body=body)

    assert response.status_code == status, (
        f"should refuse {body} with {status}: {response.status_code} {response.text[:300]}"
    )
    if field is not None:
        problem = response.parse(ProblemDocument)
        assert field in _violated_fields(problem), f"should name {field}: {problem.context}"


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_an_unknown_token_id_is_not_found_and_its_revoke_is_a_no_op(
    admin_operator_session: PersonaSession,
) -> None:
    client = admin_operator_session.client

    _problem(client.get(_token_path(scratch.UNKNOWN_ID)), 404, "GET on an unknown token id")
    revoked = _revoke(client, scratch.UNKNOWN_ID, RevokeReason.no_longer_needed)
    assert revoked.status_code == 204, f"revoke: {revoked.status_code} {revoked.text[:300]}"


def _valid_body(operation: Operation) -> dict[str, JsonValue] | None:
    if operation.method == "GET":
        return None
    if operation.template.endswith("/revoke"):
        return _revoke_body()
    return _create_body(scratch.scratch_name("api-token"))


@pytest.mark.requires_seed("dev_lead")
@pytest.mark.security
@pytest.mark.parametrize("operation", AUTHENTICATOR_OPERATIONS, ids=lambda op: op.label)
def test_a_caller_without_the_admin_role_cannot_manage_tokens(
    lead_session: PersonaSession, operation: Operation
) -> None:
    response = lead_session.client.request(
        operation.method, operation.path, json_body=_valid_body(operation)
    )

    problem = _problem(response, 403, f"{operation.label} for a caller without the admin role")
    assert problem.context.get("reason") == "admin_role_required", problem.context


@dataclass(frozen=True)
class PersonalToken:
    token: str
    token_id: str


@pytest.fixture(scope="session")
def instance_token() -> str:
    token = os.environ.get("INSIGHT_SQL_API_TOKEN", "").strip()
    if token:
        return token

    candidates = candidate_env_files(_REPO_ROOT, os.environ)
    env_file = next((path for path in candidates if path.is_file()), None)
    stand_env = parse_env_file(env_file) if env_file else {}
    token = stand_env.get("SQL_API_TOKEN", "").strip()
    if not token:
        pytest.fail(
            "The manifest declares sql_api. Set INSIGHT_SQL_API_TOKEN or supply "
            "SQL_API_TOKEN in the compose env file.",
            pytrace=False,
        )
    return token


@pytest.fixture
def personal_token(
    instance_token: str, admin_operator_session: PersonaSession
) -> Iterator[PersonalToken]:
    client = admin_operator_session.client
    token = _create(client, scratch.scratch_name("api-token"))
    try:
        yield PersonalToken(token.token, token.token_id)
    finally:
        _release(client, token.token_id)


def _ask(client: ApiClient, token: str, sql: str = READ_ONLY_QUERY) -> ApiResponse:
    return client.post(
        SQL_QUERY, json_body={"sql": sql}, headers={"Authorization": f"Bearer {token}"}
    )


def _query(client: ApiClient, token: str) -> int:
    return _ask(client, token).status_code


def _rows(client: ApiClient, token: str, sql: str = READ_ONLY_QUERY) -> list[JsonValue]:
    response = _ask(client, token, sql)
    assert response.status_code == 200, f"query: {response.status_code} {response.text[:300]}"
    body = response.json()
    assert isinstance(body, dict), f"query answered a non-object body: {response.text[:300]}"
    rows = body["rows"]
    assert isinstance(rows, list), f"query answered non-list rows: {response.text[:300]}"
    return rows


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.requires_sql_api
@pytest.mark.versatility
def test_a_personal_token_returns_the_rows_the_instance_token_does(
    api_client: ApiClient, instance_token: str, personal_token: PersonalToken
) -> None:
    assert (
        _rows(api_client, personal_token.token) == _rows(api_client, instance_token) == [{"one": 1}]
    )


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.requires_sql_api
@pytest.mark.security
def test_a_revoked_token_gets_401_within_the_cache_window(
    instance_token: str,
    admin_operator_session: PersonaSession,
    api_client: ApiClient,
    personal_token: PersonalToken,
) -> None:
    assert _query(api_client, personal_token.token) == 200

    revoked = _revoke(
        admin_operator_session.client, personal_token.token_id, RevokeReason.key_compromise
    )
    assert revoked.status_code == 204, f"revoke: {revoked.status_code} {revoked.text[:300]}"

    wait_until(
        lambda: _query(api_client, personal_token.token) == 401,
        timeout_s=REVOCATION_DEADLINE_S,
        interval_s=1.0,
        description="the revoked personal token to get 401",
    )
    assert _query(api_client, instance_token) == 200


@pytest.mark.security
@pytest.mark.requires_sql_api
def test_an_unknown_well_formed_token_gets_401(api_client: ApiClient, instance_token: str) -> None:
    assert TOKEN_SHAPE.fullmatch(UNKNOWN_TOKEN) is not None
    assert _query(api_client, UNKNOWN_TOKEN) == 401


class _V3Board(BaseModel):
    id: str


class _V3Boards(BaseModel):
    items: list[_V3Board]


V3_BOARDS: Final[str] = v3_path("/v1/dashboards")


@pytest.fixture
def owned_token(admin_operator_session: PersonaSession) -> Iterator[PersonalToken]:
    client = admin_operator_session.client
    token = _create(client, scratch.scratch_name("api-token"))
    try:
        yield PersonalToken(token.token, token.token_id)
    finally:
        _release(client, token.token_id)


def _v3_boards(client: ApiClient, token: str | None = None) -> ApiResponse:
    headers = {"Authorization": f"Bearer {token}"} if token is not None else None
    return client.get(V3_BOARDS, params={"limit": 200}, headers=headers)


def _board_ids(response: ApiResponse, who: str) -> set[str]:
    assert response.status_code == 200, f"{who}: {response.status_code} {response.text[:300]}"
    return {board.id for board in response.parse(_V3Boards).items}


@pytest.mark.requires_v3_core
@pytest.mark.requires_seed("admin_operator")
@pytest.mark.versatility
def test_a_personal_token_sees_the_v3_boards_its_owner_sees(
    admin_operator_session: PersonaSession, api_client: ApiClient, owned_token: PersonalToken
) -> None:
    by_token = _board_ids(_v3_boards(api_client, owned_token.token), "the personal token")
    by_session = _board_ids(_v3_boards(admin_operator_session.client), "the owner's session")

    assert by_token == by_session


@pytest.mark.requires_v3_core
@pytest.mark.requires_seed("admin_operator")
@pytest.mark.security
def test_a_revoked_token_loses_the_v3_api_within_the_cache_window(
    admin_operator_session: PersonaSession, api_client: ApiClient, owned_token: PersonalToken
) -> None:
    assert _v3_boards(api_client, owned_token.token).status_code == 200

    revoked = _revoke(
        admin_operator_session.client, owned_token.token_id, RevokeReason.key_compromise
    )
    assert revoked.status_code == 204, f"revoke: {revoked.status_code} {revoked.text[:300]}"

    wait_until(
        lambda: _v3_boards(api_client, owned_token.token).status_code == 401,
        timeout_s=REVOCATION_DEADLINE_S,
        interval_s=1.0,
        description="the revoked personal token to get 401 on the v3 API",
    )


@pytest.mark.requires_v3_core
@pytest.mark.security
def test_an_unknown_well_formed_token_gets_401_on_the_v3_api(api_client: ApiClient) -> None:
    response = _v3_boards(api_client, UNKNOWN_TOKEN)

    problem = _problem(response, 401, "an unknown token on the v3 API")
    assert problem.context.get("reason") == "invalid_api_token", problem.context


@pytest.fixture
def sql_only_token(admin_operator_session: PersonaSession) -> Iterator[PersonalToken]:
    client = admin_operator_session.client
    token = _create(client, scratch.scratch_name("api-token"), scopes=(TokenScope.sql_read,))
    try:
        yield PersonalToken(token.token, token.token_id)
    finally:
        _release(client, token.token_id)


@pytest.mark.requires_v3_core
@pytest.mark.requires_seed("admin_operator")
@pytest.mark.security
def test_a_token_without_the_v3_api_scope_is_refused_on_the_v3_api(
    api_client: ApiClient, sql_only_token: PersonalToken
) -> None:
    for attempt in (1, 2):
        response = _v3_boards(api_client, sql_only_token.token)

        problem = _problem(response, 403, f"attempt {attempt} of a sql:read token on the v3 API")
        assert problem.context == {"reason": "insufficient_scope", "scope": "v3:api"}, (
            problem.context
        )
        assert response.headers.get("cache-control") == "no-store"


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.requires_sql_api
@pytest.mark.requires_v3_core
@pytest.mark.security
def test_a_token_without_the_sql_scope_is_refused_on_the_sql_api(
    admin_operator_session: PersonaSession, api_client: ApiClient, instance_token: str
) -> None:
    client = admin_operator_session.client
    token = _create(client, scratch.scratch_name("api-token"), scopes=(TokenScope.v3_api,))
    try:
        problem = _problem(_ask(api_client, token.token), 403, "a v3:api token on the SQL API")
        assert problem.context.get("scope") == "sql:read", problem.context
        assert _v3_boards(api_client, token.token).status_code == 200
    finally:
        _release(client, token.token_id)


RAW_DATA: Final[str] = v3_path("/v1/raw-data")


def _raw_record(client: ApiClient, token: str) -> ApiResponse:
    return client.post(
        RAW_DATA,
        json_body={"dataset": scratch.scratch_name("absent-dataset"), "raw_data": {"n": 1}},
        headers={"Authorization": f"Bearer {token}"},
    )


@pytest.mark.requires_v3_core
@pytest.mark.requires_seed("admin_operator")
@pytest.mark.security
@pytest.mark.parametrize(
    ("scopes", "status"),
    [
        ((TokenScope.v3_data_write,), 404),
        ((TokenScope.v3_api,), 403),
    ],
    ids=["data-write-reaches-the-ingest", "api-only-is-refused"],
)
def test_only_a_token_with_the_data_write_scope_reaches_the_raw_data_ingest(
    admin_operator_session: PersonaSession,
    api_client: ApiClient,
    scopes: tuple[TokenScope, ...],
    status: int,
) -> None:
    client = admin_operator_session.client
    token = _create(client, scratch.scratch_name("api-token"), scopes=scopes)
    try:
        problem = _problem(_raw_record(api_client, token.token), status, f"raw data with {scopes}")
        if status == 403:
            assert problem.context.get("reason") == "insufficient_scope", problem.context
    finally:
        _release(client, token.token_id)
