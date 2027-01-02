"""What GitLab says about a user account reaches the shared identity inputs.

The claims a user record publishes arrive in `identity.identity_inputs` under the
numeric user id that `gitlab__pull_requests` keys a merge request's author on; a
merge request's commits contribute no claim, since a commit says nothing about who
opened the request and a claim cannot be withdrawn; one address published as
both `email` and `public_email` is one claim, attributed to `email`; and the id of a
bot or of a user GitLab does not list as `active` is closed, so the persons-seed
mints no person for it.
"""

from __future__ import annotations

import uuid
from dataclasses import dataclass

import pytest
from insight_datapath import clickhouse
from insight_datapath.connector_path import ConnectorPath
from insight_datapath.instance import InstanceConfig

pytestmark = pytest.mark.fixture

USERS = "bronze_gitlab.users"
REQUESTS = "bronze_gitlab.pull_requests"
COMMITS = "bronze_gitlab.pull_request_commits"

type BronzeValue = str | int | bool | None
type BronzeRow = dict[str, BronzeValue]

READ_AT = "2026-10-02T00:00:00Z"


@dataclass(frozen=True)
class Envelope:
    tenant: str
    run_tag: str

    def row(self, unique_key: str) -> BronzeRow:
        return {
            "_airbyte_raw_id": str(uuid.uuid4()),
            "_airbyte_extracted_at": READ_AT,
            "_airbyte_meta": "{}",
            "_airbyte_generation_id": 0,
            "insight_tenant_id": self.tenant,
            "insight_source_id": f"gitlab-{self.run_tag}",
            "data_source": "insight_gitlab",
            "collected_at": READ_AT,
            "unique_key": unique_key,
        }


def _user(
    envelope: Envelope,
    user_id: int,
    name: str,
    email: str = "",
    public_email: str = "",
    state: str = "active",
    bot: bool = False,
) -> BronzeRow:
    return envelope.row(f"u-{user_id}") | {
        "id": user_id,
        "username": f"user-{user_id}",
        "name": name,
        "state": state,
        "email": email,
        "public_email": public_email,
        "commit_email": "",
        "bot": bot,
    }


def _request(envelope: Envelope, iid: int, author_id: int) -> BronzeRow:
    return envelope.row(f"mr-{iid}") | {
        "project_id": 101,
        "iid": iid,
        "id": 90_000 + iid,
        "title": "change",
        "state": "merged",
        "author_id": author_id,
        "author_username": f"user-{author_id}",
        "author_name": "Request Author",
        "reviewers": "[]",
        "labels": "[]",
        "assignee_ids": "[]",
        "source_branch": "feature",
        "target_branch": "main",
        "created_at": "2026-10-01T08:00:00Z",
        "updated_at": "2026-10-01T13:00:00Z",
        "merged_at": "2026-10-01T09:00:00Z",
    }


def _commit(envelope: Envelope, sha: str, iid: int, author_email: str) -> BronzeRow:
    return envelope.row(f"mc-{sha}") | {
        "project_id": 101,
        "mr_iid": iid,
        "mr_updated_at": "2026-10-01T13:00:00Z",
        "sha": sha,
        "short_id": sha[:8],
        "title": "change",
        "message": "change",
        "author_name": "Someone Else",
        "author_email": author_email,
        "authored_date": "2026-10-01T08:30:00Z",
        "committer_name": "Someone Else",
        "committer_email": author_email,
        "committed_date": "2026-10-01T08:30:00Z",
        "parent_ids": "[]",
    }


def _account_id(run_tag: str) -> int:
    return 700_000 + int(run_tag[:5], 16) % 100_000


def _claims(cfg: InstanceConfig, account_id: int) -> list[tuple[str, str, str]]:
    rows = clickhouse.query(
        cfg,
        "SELECT value_type, value, value_field_name FROM identity.identity_inputs"
        f" WHERE insight_source_type = 'gitlab' AND source_account_id = '{account_id}'"
        "   AND operation_type = 'UPSERT' ORDER BY value_type, value",
    )
    return [(row[0], row[1], row[2]) for row in rows]


def _binding(cfg: InstanceConfig, account_id: int) -> str:
    """The operation of the id row the persons-seed reads as the account's state: the
    first in its `_synced_at DESC, value_type, value` order."""
    rows = clickhouse.query(
        cfg,
        "SELECT operation_type FROM identity.identity_inputs"
        f" WHERE insight_source_type = 'gitlab' AND source_account_id = '{account_id}'"
        "   AND value_type = 'id'"
        " ORDER BY _synced_at DESC, value LIMIT 1",
    )
    return rows[0][0] if rows else ""


def test_gitlab_publishes_its_account_claims_and_infers_none_from_commits(
    connector_path: ConnectorPath, instance_cfg: InstanceConfig, tenant: str, run_tag: str
) -> None:
    """The account's own id, address and name arrive; the address on a commit its merge
    request carries does not, and the account it gets states no id."""
    envelope = Envelope(tenant, run_tag)
    account_id = _account_id(run_tag)
    published = f"author.{run_tag}@example.com"
    display_name = "Request Author"
    commit_author = f"committer.{run_tag}@example.com"

    connector_path.build(
        {
            USERS: [_user(envelope, account_id, display_name, email=published)],
            REQUESTS: [_request(envelope, 1, account_id)],
            COMMITS: [_commit(envelope, f"sha-{run_tag}", 1, commit_author)],
        }
    )

    claims = [(kind, value) for kind, value, _ in _claims(instance_cfg, account_id)]
    assert claims == [
        ("display_name", display_name),
        ("email", published),
        ("id", str(account_id)),
    ], "the persons-seed binds an account only through its id row"

    inferred = clickhouse.query(
        instance_cfg,
        "SELECT count() FROM identity.identity_inputs"
        f" WHERE insight_source_type = 'gitlab' AND value = '{commit_author}'",
    )
    assert int(inferred[0][0]) == 0, (
        "an address from the request's commits was claimed for an account — a commit says "
        "nothing about who opened the request, and the claim cannot be withdrawn later"
    )

    unowned = clickhouse.query(
        instance_cfg,
        "SELECT value_type FROM identity.identity_inputs"
        " WHERE insight_source_type = 'gitlab-commit-email'"
        f"   AND source_account_id = '{commit_author}' ORDER BY value_type",
    )
    assert [row[0] for row in unowned] == ["display_name", "email"], (
        "an address no account claims waits for an operator; an id row would let the "
        "persons-seed mint a person for it"
    )


def test_a_bot_or_an_inactive_user_closes_its_account_id(
    connector_path: ConnectorPath, instance_cfg: InstanceConfig, tenant: str, run_tag: str
) -> None:
    """A bot and a user GitLab does not list as `active` close their id. An active user
    keeps it open, and so does a request author no directory row describes: an unknown
    state is not an inactive one."""
    envelope = Envelope(tenant, run_tag)
    active = _account_id(run_tag)
    blocked = active + 1
    bot = active + 2
    unlisted = active + 3

    connector_path.build(
        {
            USERS: [
                _user(envelope, active, "Active User"),
                _user(envelope, blocked, "Blocked User", state="blocked"),
                _user(envelope, bot, "Deploy Bot", bot=True),
            ],
            REQUESTS: [_request(envelope, 1, unlisted)],
        }
    )

    expected = {
        "active user": (active, "UPSERT"),
        "blocked user": (blocked, "DELETE"),
        "bot": (bot, "DELETE"),
        "request author without a directory row": (unlisted, "UPSERT"),
    }
    bindings = {case: _binding(instance_cfg, account) for case, (account, _) in expected.items()}
    assert bindings == {case: operation for case, (_, operation) in expected.items()}, (
        "the persons-seed mints a person for every open account id, so a bot or an inactive "
        "user must close it and every other account must keep it open"
    )


def test_one_address_published_in_both_fields_is_one_claim(
    connector_path: ConnectorPath, instance_cfg: InstanceConfig, tenant: str, run_tag: str
) -> None:
    """A user showing the same address twice yields one claim attributed to `email`; the
    build runs the model's `unique` data test, so two rows under one key fail there."""
    envelope = Envelope(tenant, run_tag)
    account_id = _account_id(run_tag)
    published = f"both.{run_tag}@example.com"

    connector_path.build(
        {
            USERS: [
                _user(envelope, account_id, "Both Fields", email=published, public_email=published)
            ]
        }
    )

    claims = _claims(instance_cfg, account_id)
    emails = [(value, field) for kind, value, field in claims if kind == "email"]
    assert emails == [(published, "bronze_gitlab.users.email")], (
        "one address published in both fields must be one claim, and its provenance must not "
        "depend on the order the rows happened to arrive in"
    )
