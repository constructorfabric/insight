"""Authenticator response shapes — GENERATED, do not edit.

Regenerate with:

    uv run --project tests --frozen python tests/generate_schemas.py

Source: `docs/components/backend/authenticator/openapi.json`, generated offline
by `cargo run -p authenticator -- openapi` and drift-gated in CI beside the
analytics document — same provenance, same guarantee that these models describe
the structs that serialize the wire.

SMALL ON PURPOSE, and it is the document that is small: every success body on
`/auth/*` is declared as a bare `type: object` with no properties, because those
handlers answer untyped JSON. So what the contract describes today is the error
envelope, and that is what this module holds. A handler that gains a typed
response appears here on the next regeneration — which is the reason this file
exists rather than the service being listed as having nothing to generate.

Two consequences worth knowing while it stays this small:

* The envelope here is the CONTRACT's, generated and drift-gated; the one in
  `common.ProblemDocument` is hand-written from observed bodies and is what the
  suite asserts with today. They agree field for field, with one difference: the
  contract REQUIRES `context`, where the hand-written model defaults it to `{}`.
* No status code comes from this document either — the same `.standard_errors`
  stamping applies (#1669).
"""

from __future__ import annotations

from enum import StrEnum
from typing import Any

from pydantic import BaseModel, ConfigDict, Field


class PageInfo(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    limit: int = Field(..., ge=0)
    next_cursor: str | None = None
    prev_cursor: str | None = None


class Problem(BaseModel):
    """
    RFC 9457 problem+json. `context` varies by error category.
    """
    model_config = ConfigDict(
        extra='forbid',
    )
    context: dict[str, Any]
    detail: str
    instance: str | None = None
    status: int
    title: str
    trace_id: str | None = None
    type: str


class RevokeReason(StrEnum):
    no_longer_needed = 'no_longer_needed'
    superseded = 'superseded'
    key_compromise = 'key_compromise'


class TokenScope(StrEnum):
    sql_read = 'sql:read'
    v3_api = 'v3:api'
    v3_mcp = 'v3:mcp'
    v3_data_write = 'v3:data-write'


class ApiTokenEntry(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    created_at: str
    expires_at: str
    hint: str
    label: str
    scopes: list[TokenScope]
    token_id: str


class ApiTokenRequest(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    label: str
    lifetime_days: int = Field(..., ge=1, le=365)
    scopes: list[TokenScope] = Field(..., min_length=1)


class CreatedApiToken(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    created_at: str
    expires_at: str
    hint: str
    label: str
    scopes: list[TokenScope]
    token: str = Field(..., description='Shown in this response only; the service keeps its hash.')
    token_id: str


class PageApiTokenEntry(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    items: list[ApiTokenEntry]
    page_info: PageInfo


class RevokeApiTokenRequest(BaseModel):
    model_config = ConfigDict(
        extra='forbid',
    )
    reason: RevokeReason
