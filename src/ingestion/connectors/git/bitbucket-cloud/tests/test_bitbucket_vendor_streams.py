"""Mock-server tests for the Bitbucket vendor streams.

The vendor-specific hazards under test: the four-state path filter and the
pagelen-50 cap on /pullrequests, the activity stream's synthesized key
(entries carry no id), per-repository 403 skipping (the exact incident class
that used to break syncs: some repos 403 even on a valid token), and the
literal-"None" guard on every hoisted field.

Coverage matrix rows: full_refresh_single_page, incremental_state,
tenant_source_stamping, schema_conformance, substream_partition,
error_ignore (403), error_retry (429), transformations (None-guard).
"""

from __future__ import annotations

import json
from collections.abc import Callable, Iterable
from datetime import datetime
from typing import Any
from urllib.parse import parse_qs, unquote_plus, urlparse

import freezegun
import pytest
from airbyte_cdk.models import (
    AirbyteMessage,
    AirbyteStateBlob,
    AirbyteStateMessage,
    AirbyteStateType,
    AirbyteStreamState,
    FailureType,
    StreamDescriptor,
    SyncMode,
)
from config import BB_URL, PROXY_URL, BitbucketCloudConfigBuilder
from connector_tests import (
    ANY_QUERY_PARAMS,
    HttpMocker,
    HttpRequest,
    HttpResponse,
    assert_records_conform,
    read_stream,
    read_streams,
)

_CONNECTOR = "git/bitbucket-cloud"
_REPOS_URL = f"{BB_URL}/repositories/acme"
_FROZEN = "2026-07-01T00:00:00Z"


def _instant(stamp: str) -> datetime:
    normalized = stamp.replace("Z", "+00:00")
    try:
        return datetime.strptime(normalized, "%Y-%m-%dT%H:%M:%S.%f%z")
    except ValueError:
        return datetime.strptime(normalized, "%Y-%m-%dT%H:%M:%S%z")


def _no_literal_none(records: Iterable[AirbyteMessage]) -> None:
    for r in records:
        for key, value in r.record.data.items():
            assert value != "None", f"literal 'None' leaked into {key}"


def _repo() -> dict[str, Any]:
    # The clone link is what the repositories stream hoists to `clone_url`; every
    # pull-request stream reads repositories as its parent, so the fixture
    # carries it as the vendor does.
    return {
        "uuid": "{r-1}",
        "full_name": "acme/app",
        "slug": "app",
        "size": 734003200,
        "updated_on": "2026-06-20T10:00:00.000000+00:00",
        "links": {"clone": [{"name": "https", "href": "https://bot@bitbucket.org/acme/app.git"}]},
    }


def _repos_page() -> HttpResponse:
    return HttpResponse(body=json.dumps({"values": [_repo()]}), status_code=200)


def _pr(pr_id: int, *, author: dict[str, Any] | None) -> dict[str, Any]:
    return {
        "id": pr_id,
        "title": f"PR {pr_id}",
        "state": "MERGED",
        "draft": False,
        "author": author,
        "created_on": "2026-06-10T10:00:00.000000+00:00",
        "updated_on": "2026-06-20T10:00:00.000000+00:00",
        "merge_commit": {"hash": "a" * 12},
        "closed_by": None,
        "source": {"branch": {"name": "feat"}, "commit": {"hash": "b" * 12}},
        "destination": {"branch": {"name": "main"}, "commit": {"hash": "c" * 12}},
        "description": "d" * 3000,
        "participants": [
            {
                "user": {"uuid": "{u-2}", "display_name": "Bob"},
                "role": "REVIEWER",
                "state": "approved",
                "approved": True,
                "participated_on": "2026-06-19T00:00:00+00:00",
            }
        ],
        "comment_count": 1,
        "task_count": 0,
    }


@freezegun.freeze_time(_FROZEN)
def test_pull_requests_four_states_and_none_guard(http_mocker: HttpMocker) -> None:
    """The path carries all four states (request_parameters cannot repeat a
    key); a deleted author must surface as '' — never the text \"None\"."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {"values": [_pr(1, author={"uuid": "{u-1}", "display_name": "Alice"}), _pr(2, author=None)]}
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "pull_requests", config)

    # The four states ride on the path because request_parameters cannot repeat
    # a key; ANY_QUERY_PARAMS would match a request carrying none of them.
    pr_urls = [r.url for r in http_mocker._mocker.request_history if "pullrequests" in r.url]
    assert pr_urls, "no pull request call was made"
    for state in ("OPEN", "MERGED", "DECLINED", "SUPERSEDED"):
        assert f"state={state}" in pr_urls[0], pr_urls[0]

    assert not output.errors
    assert len(output.records) == 2
    by_id = {r.record.data["id"]: r.record.data for r in output.records}
    assert by_id[1]["author_display_name"] == "Alice"
    assert by_id[2]["author_uuid"] == ""
    # PR ids are per-repository, so the repo is part of the key.
    assert by_id[1]["unique_key"].endswith(":acme/app:1")
    assert len(by_id[1]["description"]) == 2048
    assert by_id[1]["destination_commit_sha"] == "c" * 12
    participants = json.loads(by_id[1]["participants"])
    assert participants[0]["uuid"] == "{u-2}"
    assert participants[0]["role"] == "REVIEWER"
    assert participants[0]["approved"] is True
    _no_literal_none(output.records)
    assert_records_conform(output.records, _CONNECTOR, "pull_requests", strict=True)


@freezegun.freeze_time(_FROZEN)
def test_a_403_repository_is_skipped_not_fatal(http_mocker: HttpMocker) -> None:
    """The incident class this connector exists to survive: a repository that
    403s on a valid token must not break the stream."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body="", status_code=403),
    )

    output = read_stream(_CONNECTOR, "pull_requests", config)

    assert not output.errors
    assert len(output.records) == 0


@freezegun.freeze_time(_FROZEN)
def test_a_date_filtered_listing_with_no_matches_is_not_an_error(http_mocker: HttpMocker) -> None:
    """Every discovery listing carries `updated_on >= bitbucket_start_date`, so
    an empty page there means nothing changed in the window — the same body a
    token with no access gets. Discovery must not treat it as a failure."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": []}), status_code=200),
    )

    output = read_stream(_CONNECTOR, "pull_requests", config)

    assert not output.errors
    assert len(output.records) == 0


@freezegun.freeze_time(_FROZEN)
def test_a_visibility_probe_that_reaches_no_repository_fails_the_sync(http_mocker: HttpMocker) -> None:
    """The probe asks without a date filter, so its empty page has one meaning:
    the token reaches nothing. Left unguarded the sync collects nothing and
    still reports success."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": []}), status_code=200),
    )

    output = read_stream(_CONNECTOR, "repository_visibility", config)

    assert output.errors
    message = output.errors[0].trace.error.message
    assert "visible to the token" in message, message
    assert output.errors[0].trace.error.failure_type == FailureType.config_error


@freezegun.freeze_time(_FROZEN)
def test_a_reachable_workspace_passes_the_visibility_probe(http_mocker: HttpMocker) -> None:
    """One repository is enough; the probe asks for a single one."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())

    output = read_stream(_CONNECTOR, "repository_visibility", config)

    assert not output.errors
    assert len(output.records) == 1
    assert output.records[0].record.data["workspace"] == "acme"


@freezegun.freeze_time(_FROZEN)
@pytest.mark.parametrize(
    ("username", "rest_scheme", "clone_username"),
    [
        pytest.param("bot@example.com", "Basic ", "x-bitbucket-api-token-auth", id="api-token"),
        pytest.param("", "Bearer ", "x-token-auth", id="access-token"),
    ],
)
def test_credential_family_drives_both_the_rest_scheme_and_the_clone_username(
    http_mocker: HttpMocker, username: str, rest_scheme: str, clone_username: str
) -> None:
    """Bitbucket takes an API token as Basic with the account address and an
    access token as Bearer, and the two use different static clone usernames.
    `bitbucket_username` is the only field that tells them apart, so the REST
    header and the username the proxy presents must move together with it."""
    config = BitbucketCloudConfigBuilder().with_field("bitbucket_username", username).build()
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/authors/changes", query_params=ANY_QUERY_PARAMS),
        _author_changes_page(_author_change("ada@example.com", "a" * 40)),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/commit/{'a' * 40}", query_params=ANY_QUERY_PARAMS),
        _resolved_commit("a" * 40, "ada@example.com", "acc-42"),
    )

    output = read_stream(_CONNECTOR, "commit_authors", config)

    assert not output.errors
    by_host = {r.url: r.headers for r in http_mocker._mocker.request_history}
    rest = next(h for u, h in by_host.items() if u.startswith(BB_URL))
    proxy = next(h for u, h in by_host.items() if u.startswith(PROXY_URL))
    assert rest["Authorization"].startswith(rest_scheme), rest["Authorization"][:16]
    assert proxy["X-Git-Username"] == clone_username


@freezegun.freeze_time(_FROZEN)
@pytest.mark.parametrize(
    ("stream", "endpoint", "body"),
    [
        (
            "pull_request_comments",
            "comments",
            {
                "values": [
                    {
                        "id": 77,
                        "user": None,
                        "content": None,
                        "deleted": False,
                        "created_on": "2026-06-20T10:00:00.000000+00:00",
                        "updated_on": "2026-06-20T10:00:00.000000+00:00",
                    }
                ]
            },
        ),
        (
            "pull_request_commits",
            "commits",
            {
                "values": [
                    {
                        "type": "commit",
                        "hash": "a" * 12,
                        "date": "2026-06-19T10:00:00+00:00",
                        "message": "feat: x",
                        "author": {"raw": "Alice <alice@example.com>"},
                        "parents": [{"hash": "b" * 12}],
                    }
                ]
            },
        ),
        (
            "pull_request_diffstat",
            "diffstat",
            {
                "values": [
                    {
                        "type": "diffstat",
                        "status": "modified",
                        "lines_added": 1,
                        "lines_removed": 0,
                        "old": {"path": "src/a.py"},
                        "new": {"path": "src/a.py"},
                    }
                ]
            },
        ),
        (
            "pull_request_activity",
            "activity",
            {
                "values": [
                    {
                        "approval": {
                            "date": "2026-06-21T10:00:00+00:00",
                            "user": {"uuid": "{u-1}", "display_name": "Alice"},
                        }
                    }
                ]
            },
        ),
    ],
)
def test_a_403_repository_does_not_truncate_a_child_streams_walk(
    http_mocker: HttpMocker, stream: str, endpoint: str, body: dict[str, Any]
) -> None:
    """The fan-out parents walk repositories in ascending updated_on order, so
    a repository the vendor refuses (403) mid-walk must be skipped — failing
    instead aborts partition generation and silently drops every repository
    updated after it. The refused repository sorts FIRST here so the healthy
    one is only reached if the walk survives."""
    config = BitbucketCloudConfigBuilder().build()
    dead = _repo() | {
        "uuid": "{r-0}",
        "full_name": "acme/suspended",
        "slug": "suspended",
        "updated_on": "2026-06-01T10:00:00.000000+00:00",
    }
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [dead, _repo()]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/suspended/pullrequests", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body="Repository currently not available.", status_code=403),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_pr(9, author=None)]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests/9/{endpoint}", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps(body), status_code=200),
    )

    output = read_stream(_CONNECTOR, stream, config)

    assert not output.errors
    assert output.records, "the walk stopped at the refused repository"
    assert {r.record.data["repo_full_name"] for r in output.records} == {"acme/app"}


@freezegun.freeze_time(_FROZEN)
def test_activity_synthesizes_distinct_keys_without_ids(http_mocker: HttpMocker) -> None:
    """Activity entries carry no id: the (kind, date, actor) key must be
    distinct per entry and free of the literal \"None\"."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_pr(9, author=None)]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests/9/activity", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "values": [
                        {
                            "approval": {
                                "date": "2026-06-21T10:00:00+00:00",
                                "user": {"uuid": "{u-1}", "display_name": "Alice"},
                            }
                        },
                        {
                            "update": {
                                "date": "2026-06-20T09:00:00+00:00",
                                "state": "OPEN",
                                "author": {"uuid": "{u-2}", "display_name": "Bob"},
                                "source": {"commit": {"hash": "c" * 12}},
                            }
                        },
                    ]
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "pull_request_activity", config)

    assert not output.errors
    assert len(output.records) == 2
    keys = [r.record.data["unique_key"] for r in output.records]
    assert len(set(keys)) == 2, keys
    kinds = sorted(r.record.data["kind"] for r in output.records)
    assert kinds == ["approval", "update"]
    _no_literal_none(output.records)
    assert_records_conform(output.records, _CONNECTOR, "pull_request_activity", strict=True)


@freezegun.freeze_time(_FROZEN)
def test_comments_store_trimmed_bodies_and_inline(http_mocker: HttpMocker) -> None:
    """The silver comments model consumes body and the inline location; the
    body is content.raw trimmed to 2048 chars."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_pr(9, author=None)]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests/9/comments", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "values": [
                        {
                            "id": 77,
                            "user": {"uuid": "{u-1}", "display_name": "Alice"},
                            "content": {"raw": "x" * 3000},
                            "inline": {"path": "src/a.py", "to": 12},
                            "deleted": False,
                            "created_on": "2026-06-20T10:00:00.000000+00:00",
                            "updated_on": "2026-06-20T10:00:00.000000+00:00",
                        },
                        {
                            "id": 78,
                            "user": None,
                            "content": None,
                            "deleted": False,
                            "created_on": "2026-06-20T10:00:00.000000+00:00",
                            "updated_on": "2026-06-20T10:00:00.000000+00:00",
                        },
                    ]
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "pull_request_comments", config)

    assert not output.errors
    by_id = {r.record.data["id"]: r.record.data for r in output.records}
    assert len(by_id[77]["body"]) == 2048
    assert by_id[77]["inline_path"] == "src/a.py"
    assert by_id[77]["inline_to"] == 12
    assert by_id[78]["body"] == ""
    _no_literal_none(output.records)
    assert_records_conform(output.records, _CONNECTOR, "pull_request_comments", strict=True)


@freezegun.freeze_time(_FROZEN)
def test_pull_request_commits_store_only_the_edge(http_mocker: HttpMocker) -> None:
    """PR<->commit membership is vendor-only, and the raw nested payload stays
    out of bronze — but the commit message is kept, because a declined pull
    request's head never merges and the proxy walk never reaches it."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_pr(9, author=None)]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests/9/commits", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "values": [
                        {
                            "type": "commit",
                            "hash": "a" * 12,
                            "date": "2026-06-19T10:00:00+00:00",
                            "message": "feat: x",
                            "summary": {"raw": "feat: x"},
                            "author": {"raw": "Alice <alice@example.com>"},
                            "parents": [{"hash": "b" * 12}],
                            "links": {"self": {"href": "https://api.bitbucket.org/x"}},
                            "repository": {"full_name": "acme/app"},
                            "rendered": {},
                        }
                    ]
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "pull_request_commits", config)

    assert not output.errors
    rec = output.records[0].record.data
    assert rec["sha"] == "a" * 12
    assert rec["pr_id"] == 9
    assert rec["repo_full_name"] == "acme/app"
    assert rec["unique_key"].endswith(f":acme/app:9:{'a' * 12}")
    assert rec["message"] == "feat: x"
    assert "links" not in rec and "parents" not in rec and "rendered" not in rec
    _no_literal_none(output.records)
    assert_records_conform(output.records, _CONNECTOR, "pull_request_commits", strict=True)


@freezegun.freeze_time(_FROZEN)
def test_diffstat_rows_and_uncomputable_diff(http_mocker: HttpMocker) -> None:
    """Bitbucket carries no diff totals on the PR itself, so per-file diffstat
    rows are the only source of PR size. A PR whose branches share no history
    answers 400 — a property of that PR, not a broken request."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_pr(9, author=None)]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests/9/diffstat", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "values": [
                        {
                            "type": "diffstat",
                            "status": "modified",
                            "lines_added": 12,
                            "lines_removed": 3,
                            "old": {"path": "src/a.py"},
                            "new": {"path": "src/a.py"},
                        },
                        {
                            "type": "diffstat",
                            "status": "removed",
                            "lines_added": 0,
                            "lines_removed": 40,
                            "old": {"path": "src/gone.py"},
                            "new": None,
                        },
                    ]
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "pull_request_diffstat", config)

    assert not output.errors
    by_path = {r.record.data["file_path"]: r.record.data for r in output.records}
    assert (by_path["src/a.py"]["lines_added"], by_path["src/a.py"]["lines_removed"]) == (12, 3)
    assert by_path["src/gone.py"]["status"] == "removed"
    assert by_path["src/gone.py"]["old_path"] == "src/gone.py"
    assert by_path["src/a.py"]["unique_key"].endswith(":acme/app:9:src/a.py")
    assert "old" not in by_path["src/a.py"] and "new" not in by_path["src/a.py"]
    _no_literal_none(output.records)
    assert_records_conform(output.records, _CONNECTOR, "pull_request_diffstat", strict=True)


@freezegun.freeze_time(_FROZEN)
def test_diffstat_without_common_ancestor_is_skipped(http_mocker: HttpMocker) -> None:
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_pr(9, author=None)]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests/9/diffstat", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"type": "error", "error": {"message": "No common ancestor"}}), status_code=400),
    )

    output = read_stream(_CONNECTOR, "pull_request_diffstat", config)

    assert not output.errors
    assert len(output.records) == 0


@freezegun.freeze_time(_FROZEN)
def test_workspace_members_stamping(http_mocker: HttpMocker) -> None:
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(
        HttpRequest(f"{BB_URL}/workspaces/acme/members", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "values": [
                        {"user": {"account_id": "aid-1", "display_name": "Alice", "nickname": "alice", "uuid": "{u-1}"}}
                    ]
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "workspace_members", config)

    assert not output.errors
    rec = output.records[0].record.data
    assert rec["insight_tenant_id"] == config["insight_tenant_id"]
    assert rec["workspace"] == "acme"
    assert rec["account_id"] == "aid-1"
    _no_literal_none(output.records)
    assert_records_conform(output.records, _CONNECTOR, "workspace_members", strict=True)


@freezegun.freeze_time(_FROZEN)
def test_pipelines_row_conforms_and_an_empty_page_is_not_an_error(http_mocker: HttpMocker) -> None:
    """A repository with pipelines disabled answers an empty page, which is a
    defined answer rather than a failure — but the declared schema still has to
    hold for a repository that has them."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pipelines/", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "values": [
                        {
                            "uuid": "{p-1}",
                            "build_number": 42,
                            "state": {"name": "COMPLETED", "result": {"name": "SUCCESSFUL"}},
                            "created_on": "2026-06-25T10:00:00.000000+00:00",
                            "completed_on": "2026-06-25T10:05:00.000000+00:00",
                            "target": {"ref_name": "main"},
                            "trigger": {"name": "PUSH"},
                        }
                    ]
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "pipelines", config)

    assert not output.errors
    assert len(output.records) == 1
    _no_literal_none(output.records)
    assert_records_conform(output.records, _CONNECTOR, "pipelines", strict=True)


@pytest.mark.parametrize("quota", [{}, {"x-ratelimit-remaining": "0"}], ids=["no quota header", "no quota left"])
@freezegun.freeze_time(_FROZEN)
def test_a_429_is_retried_rather_than_failing_the_stream(http_mocker: HttpMocker, quota: dict[str, str]) -> None:
    """Bitbucket meters the API, and a refusal is transient by nature: the
    stream must wait it out and still deliver the page."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        [
            HttpResponse(body="", status_code=429, headers={"Retry-After": "0", **quota}),
            HttpResponse(
                body=json.dumps({"values": [_pr(1, author={"uuid": "{u-1}", "display_name": "Alice"})]}),
                status_code=200,
            ),
        ],
    )

    output = read_stream(_CONNECTOR, "pull_requests", config)

    assert not output.errors
    assert len(output.records) == 1


def _author_changes_page(*rows: dict[str, Any], next_page_token: str | None = None) -> HttpResponse:
    return HttpResponse(body=json.dumps({"items": list(rows), "next_page_token": next_page_token}), status_code=200)


def _author_change(
    email: str,
    sha: str,
    changed_at: str = "2026-06-20T10:00:00.000001Z",
    committed: str = "2026-06-15T10:00:00+00:00",
    repo: str = "app",
) -> dict[str, Any]:
    return {
        "author_email": email,
        "author_name": "Dev",
        "changed_at": changed_at,
        "first_seen_at": changed_at,
        "last_committed_date": committed,
        "sample": {"repo_url": f"https://bitbucket.org/acme/{repo}.git", "sha": sha},
    }


@freezegun.freeze_time(_FROZEN)
def test_a_proxy_401_is_the_proxy_token_and_fails_as_a_config_error(http_mocker: HttpMocker) -> None:
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_repo_with_clone()]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/branches", query_params=ANY_QUERY_PARAMS), HttpResponse(body="", status_code=401)
    )

    output = read_stream(_CONNECTOR, "branches", config, expecting_exception=True)

    assert output.errors
    assert output.errors[-1].trace.error.failure_type == FailureType.config_error


def _repo_with_clone() -> dict[str, Any]:
    return _repo()


@freezegun.freeze_time(_FROZEN)
@pytest.mark.parametrize("status", [404, 413, 422])
def test_a_repository_the_proxy_cannot_serve_is_skipped_and_the_rest_are_read(
    http_mocker: HttpMocker, status: int
) -> None:
    """404 gone at origin, 413 over the cache cap, 422 failing to refresh
    several times in a row: each is permanent for one repository, so the
    stream reads the others and the sync succeeds."""
    config = BitbucketCloudConfigBuilder().build()
    broken = _repo() | {
        "uuid": "{r-0}",
        "full_name": "acme/broken",
        "slug": "broken",
        "links": {"clone": [{"name": "https", "href": "https://bot@bitbucket.org/acme/broken.git"}]},
    }
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [broken, _repo()]}), status_code=200),
    )
    for repo, response in (
        ("broken", HttpResponse(body="", status_code=status)),
        ("app", _branches_page(_branch_row("main", "2026-06-15T10:00:00+00:00", is_default=True))),
    ):
        http_mocker.get(
            HttpRequest(
                f"{PROXY_URL}/v1/branches",
                query_params={"repo": f"https://bitbucket.org/acme/{repo}.git", "page_size": "500"},
            ),
            response,
        )

    output = read_stream(_CONNECTOR, "branches", config)

    assert not output.errors, f"status {status} must skip the repository, not fail the stream"
    assert {r.record.data["repository"] for r in output.records} == {"https://bitbucket.org/acme/app.git"}


@freezegun.freeze_time(_FROZEN)
def test_commit_authors_pair_a_git_email_with_its_account(http_mocker: HttpMocker) -> None:
    """The proxy names the authors that changed; Bitbucket names the account
    behind each one. `author.raw` is the git ident the commit rows carry, so the
    claim is keyed on that rather than on any profile address — once per
    author, whichever repository the sample commit came from."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/authors/changes", query_params=ANY_QUERY_PARAMS),
        _author_changes_page(_author_change("ada@example.com", "a" * 40)),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/commit/{'a' * 40}", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "hash": "a" * 40,
                    "date": "2026-06-15T10:00:00+00:00",
                    "message": "feat: x",
                    "author": {
                        "raw": "Ada Lovelace <ada@example.com>",
                        "user": {
                            "account_id": "acc-42",
                            "uuid": "{u-42}",
                            "nickname": "ada",
                            "display_name": "Ada Lovelace",
                        },
                    },
                    "parents": [],
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "commit_authors", config)

    assert not output.errors
    rec = output.records[0].record.data
    assert rec["author_email"] == "ada@example.com", "keyed on the git ident"
    assert rec["author_account_id"] == "acc-42"
    assert rec["author_uuid"] == "{u-42}"
    assert rec["author_nickname"] == "ada"
    assert rec["repo_full_name"] == "acme/app", "the sample's repository, from its clone URL"
    assert rec["sample_sha"] == "a" * 40
    assert rec["changed_at"] == "2026-06-20T10:00:00.000001Z"
    assert rec["unique_key"].endswith(":author:ada@example.com"), rec["unique_key"]
    assert "acme/app" not in rec["unique_key"], "one row per author, not per repository"
    assert "author" not in rec and "message" not in rec
    _no_literal_none(output.records)
    assert_records_conform(output.records, _CONNECTOR, "commit_authors", strict=True)


@freezegun.freeze_time(_FROZEN)
def test_commit_authors_drops_an_email_with_no_bitbucket_account(http_mocker: HttpMocker) -> None:
    """`author.user` is absent for a committer who holds no Bitbucket account —
    a CI or service identity. There is no account to claim the e-mail, so the
    row is dropped rather than stored as an unresolved one."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/authors/changes", query_params=ANY_QUERY_PARAMS),
        _author_changes_page(_author_change("ci@build.local", "b" * 40)),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/commit/{'b' * 40}", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "hash": "b" * 40,
                    "date": "2026-06-15T10:00:00+00:00",
                    "author": {"raw": "CI <ci@build.local>"},
                    "parents": [],
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "commit_authors", config)

    assert not output.errors
    assert len(output.records) == 0, "an unmatched e-mail claims no account"


@freezegun.freeze_time(_FROZEN)
def test_commit_authors_state_is_one_change_cursor_whatever_the_repository_count(http_mocker: HttpMocker) -> None:
    """The child carries a cursor so the change feed's cursor persists. That
    cursor is the proxy's change stamp and nothing else: no per-repository
    entries, so a sync that resolves authors from thousands of repositories
    carries the same state as one that resolves a single author."""
    config = BitbucketCloudConfigBuilder().build()
    rows = [
        _author_change(
            f"dev{n}@example.com", f"{n:x}" * 40, changed_at=f"2026-06-20T10:00:00.00000{n}Z", repo=f"repo{n}"
        )
        for n in range(1, 4)
    ]
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/authors/changes", query_params=ANY_QUERY_PARAMS), _author_changes_page(*rows)
    )
    for n in range(1, 4):
        http_mocker.get(
            HttpRequest(f"{BB_URL}/repositories/acme/repo{n}/commit/{f'{n:x}' * 40}", query_params=ANY_QUERY_PARAMS),
            _resolved_commit(f"{n:x}" * 40, f"dev{n}@example.com", f"acc-{n}"),
        )

    output = read_stream(_CONNECTOR, "commit_authors", config, sync_mode=SyncMode.incremental)

    assert not output.errors
    assert len(output.records) == 3
    state = output.state_messages[-1].state.stream.stream_state.__dict__
    parent = state["parent_state"]["author_changes"]
    assert parent == {"changed_at": "2026-06-20T10:00:00.000003Z"}, f"one cursor, the newest change: {state}"
    assert "repositories" not in json.dumps(state), f"no repository listing state: {state}"
    assert_records_conform(output.records, _CONNECTOR, "commit_authors", strict=True)


@freezegun.freeze_time(_FROZEN)
def test_a_resumed_commit_authors_sync_asks_for_changes_after_the_saved_one(http_mocker: HttpMocker) -> None:
    """A run carrying state asks the proxy only for authors changed after the
    last change it saw — the proxy stamps a change when it observes it, so no
    lookback window is needed — and lists no repositories at all."""
    config = BitbucketCloudConfigBuilder().build()
    saved = "2026-06-20T10:00:00.000001Z"
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/authors/changes", query_params=ANY_QUERY_PARAMS),
        _author_changes_page(_author_change("ada@example.com", "a" * 40, changed_at=saved)),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/commit/{'a' * 40}", query_params=ANY_QUERY_PARAMS),
        _resolved_commit("a" * 40, "ada@example.com", "acc-42"),
    )
    first = read_stream(_CONNECTOR, "commit_authors", config, sync_mode=SyncMode.incremental)
    assert not first.errors
    state = [m.state for m in first.state_messages][-1:]

    resume_mocker = HttpMocker()
    with resume_mocker:
        resume_mocker.get(
            HttpRequest(f"{PROXY_URL}/v1/authors/changes", query_params=ANY_QUERY_PARAMS), _author_changes_page()
        )

        second = read_stream(_CONNECTOR, "commit_authors", config, state=state, sync_mode=SyncMode.incremental)

        assert not second.errors
        asked = [
            parse_qs(urlparse(r.url).query).get("changed_since", [""])[0]
            for r in resume_mocker._mocker.request_history
            if r.url.startswith(f"{PROXY_URL}/v1/authors/changes")
        ]
        assert asked and all(_instant(value) == _instant(saved) for value in asked), asked
        assert not any(r.url.startswith(_REPOS_URL) for r in resume_mocker._mocker.request_history), (
            "the author feed spans the source; it lists no repositories"
        )


@freezegun.freeze_time(_FROZEN)
def test_a_commit_pushed_late_with_a_date_below_the_cursor_is_read_by_the_next_sync(http_mocker: HttpMocker) -> None:
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_repo_with_clone()]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/commits", query_params=ANY_QUERY_PARAMS),
        [
            _commits_page(_commit_row("a" * 40, "2026-06-15T10:00:00+00:00"), next_page_token=None),
            _commits_page(_commit_row("b" * 40, "2026-06-08T10:00:00+00:00"), next_page_token=None),
        ],
    )

    first = read_stream(_CONNECTOR, "commits", config)
    assert not first.errors
    resumed = read_stream(_CONNECTOR, "commits", config, state=[m.state for m in first.state_messages][-1:])

    assert not resumed.errors
    assert "b" * 40 in [r.record.data["sha"] for r in resumed.records]


@freezegun.freeze_time(_FROZEN)
def test_a_future_dated_commit_never_becomes_the_commits_cursor(http_mocker: HttpMocker) -> None:
    """A committer clock set ahead would otherwise become the saved cursor, and
    every later sync would ask for commits since a date that has not come. The
    row is dropped at the client and the cursor stays on the newest real date."""
    config = BitbucketCloudConfigBuilder().build()
    sane, future = "2026-06-15T10:00:00+00:00", "2099-01-01T00:00:00+00:00"
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_repo_with_clone()]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/commits", query_params=ANY_QUERY_PARAMS),
        _commits_page(_commit_row("a" * 40, sane), _commit_row("b" * 40, future), next_page_token=None),
    )

    output = read_stream(_CONNECTOR, "commits", config)

    assert not output.errors
    assert [r.record.data["sha"] for r in output.records] == ["a" * 40]
    saved = json.dumps(output.state_messages[-1].state.stream.stream_state.__dict__)
    assert "2099" not in saved, f"the future date leaked into state: {saved}"
    assert "2026-06-15T10:00:00" in saved, f"the newest real date must be the cursor: {saved}"


@freezegun.freeze_time(_FROZEN)
def test_a_saved_per_repository_author_state_reads_the_whole_change_feed_once(http_mocker: HttpMocker) -> None:
    """A connection upgraded from the per-repository author list carries state
    keyed on `last_committed_date` with a `repository_authors` parent. Neither
    names the change cursor, so the first sync reads the feed from its
    beginning — every author is resolved once — and saves the new shape."""
    config = BitbucketCloudConfigBuilder().build()
    old_state = AirbyteStateMessage(
        type=AirbyteStateType.STREAM,
        stream=AirbyteStreamState(
            stream_descriptor=StreamDescriptor(name="commit_authors"),
            stream_state=AirbyteStateBlob(
                {
                    "use_global_cursor": True,
                    "states": [],
                    "lookback_window": 0,
                    "state": {"last_committed_date": "2026-06-15T10:00:00+0000"},
                    "parent_state": {
                        "repository_authors": {
                            "use_global_cursor": False,
                            "lookback_window": 0,
                            "states": [
                                {
                                    "partition": {
                                        "parent_slice": {"workspace": "acme"},
                                        "repo_clone_url": "https://bitbucket.org/acme/app.git",
                                    },
                                    "cursor": {"last_committed_date": "2026-06-15T10:00:00+0000"},
                                }
                            ],
                            "state": {"last_committed_date": "2026-06-15T10:00:00+0000"},
                        }
                    },
                }
            ),
        ),
    )
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/authors/changes", query_params=ANY_QUERY_PARAMS),
        _author_changes_page(_author_change("ada@example.com", "a" * 40)),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/commit/{'a' * 40}", query_params=ANY_QUERY_PARAMS),
        _resolved_commit("a" * 40, "ada@example.com", "acc-42"),
    )

    output = read_stream(_CONNECTOR, "commit_authors", config, state=[old_state], sync_mode=SyncMode.incremental)

    assert not output.errors
    assert [r.record.data["author_email"] for r in output.records] == ["ada@example.com"]
    asked = [
        parse_qs(urlparse(r.url).query).get("changed_since", [""])[0]
        for r in http_mocker._mocker.request_history
        if r.url.startswith(f"{PROXY_URL}/v1/authors/changes")
    ]
    assert asked and all(value.startswith("1970-01-01") for value in asked), asked
    saved = output.state_messages[-1].state.stream.stream_state.__dict__
    # The CDK seeds a parent with no state of its own from the child's, so the
    # old key rides along; nothing reads it, the cursor is `changed_at`.
    assert saved["parent_state"]["author_changes"]["changed_at"] == "2026-06-20T10:00:00.000001Z", saved
    assert "repository_authors" not in saved["parent_state"], f"the old parent must not linger: {saved}"


@freezegun.freeze_time(_FROZEN)
def test_the_author_feed_is_bounded_to_the_start_date_on_every_sync(http_mocker: HttpMocker) -> None:
    """The feed holds every author in a mirror's whole history. A first sync,
    or one after the proxy lost its index, would look every one of them up at
    Bitbucket — hours of the hourly budget spent on authors whose commits
    predate what the connector collects — so every request carries the start
    date as the bound on the newest commit."""
    config = BitbucketCloudConfigBuilder().build()
    config["bitbucket_start_date"] = "2024-01-01"
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/authors/changes", query_params=ANY_QUERY_PARAMS), _author_changes_page()
    )

    output = read_stream(_CONNECTOR, "commit_authors", config, sync_mode=SyncMode.incremental)

    assert not output.errors
    bounds = [
        parse_qs(urlparse(r.url).query).get("committed_since", [""])[0]
        for r in http_mocker._mocker.request_history
        if r.url.startswith(f"{PROXY_URL}/v1/authors/changes")
    ]
    assert bounds == ["2024-01-01"], f"every feed request must carry the start date: {bounds}"


@freezegun.freeze_time(_FROZEN)
def test_a_future_dated_commit_never_reaches_the_authors_cursor(http_mocker: HttpMocker) -> None:
    """An author's commit dates are whatever the committer's clock said; the
    cursor is the proxy's change stamp, so a commit dated ahead is resolved like
    any other and leaves no trace in state."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/authors/changes", query_params=ANY_QUERY_PARAMS),
        _author_changes_page(_author_change("zed@example.com", "b" * 40, committed="2099-01-01T00:00:00+00:00")),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/commit/{'b' * 40}", query_params=ANY_QUERY_PARAMS),
        _resolved_commit("b" * 40, "zed@example.com", "acc-7"),
    )

    output = read_stream(_CONNECTOR, "commit_authors", config, sync_mode=SyncMode.incremental)

    assert not output.errors
    assert [r.record.data["author_email"] for r in output.records] == ["zed@example.com"]
    saved = json.dumps(output.state_messages[-1].state.stream.stream_state.__dict__)
    assert "2099" not in saved, f"a commit date leaked into state: {saved}"


def _resolved_commit(sha: str, email: str, account_id: str) -> HttpResponse:
    return HttpResponse(
        body=json.dumps(
            {
                "hash": sha,
                "date": "2026-06-15T10:00:00+00:00",
                "message": "feat: x",
                "author": {
                    "raw": f"Dev <{email}>",
                    "user": {"account_id": account_id, "uuid": "{u-42}", "nickname": "dev", "display_name": "Dev"},
                },
                "parents": [],
            }
        ),
        status_code=200,
    )


def _pr_listing(pr_id: int, updated_on: str) -> HttpResponse:
    return HttpResponse(
        body=json.dumps({"values": [{"id": pr_id, "updated_on": updated_on, "repo_full_name": "acme/app"}]}),
        status_code=200,
    )


@freezegun.freeze_time(_FROZEN)
def test_pr_detail_reaches_back_to_the_start_date_not_a_rolling_month(http_mocker: HttpMocker) -> None:
    """The start date is a floor, not a window. A pull request last touched five
    months ago is inside a start date of 2026-06-01 and its comments must be
    collected — a rolling 30-day window would have skipped it silently."""
    config = BitbucketCloudConfigBuilder().build()  # start date 2026-06-01
    stale = "2026-06-05T10:00:00.000000+00:00"  # ~4 weeks before _FROZEN
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        _pr_listing(31, stale),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests/31/comments", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "values": [
                        {
                            "id": 900,
                            "created_on": stale,
                            "updated_on": stale,
                            "content": {"raw": "old but in range"},
                            "user": {"uuid": "{u-1}", "account_id": "acc-1"},
                        }
                    ]
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "pull_request_comments", config)

    assert not output.errors
    assert len(output.records) == 1, "a pull request older than 30 days is still in range"
    assert output.records[0].record.data["id"] == 900


@freezegun.freeze_time(_FROZEN)
def test_pr_detail_state_advances_so_a_later_sync_resumes(http_mocker: HttpMocker) -> None:
    """The child carries a cursor so the parent's state persists. Without it the
    parent restarts at the start-date floor on every sync and re-walks the whole
    window; with it, the run emits state the next run resumes from."""
    config = BitbucketCloudConfigBuilder().build()
    updated = "2026-06-20T10:00:00.000000+00:00"
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        _pr_listing(31, updated),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests/31/diffstat", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps({"values": [{"status": "modified", "new": {"path": "a.txt"}, "lines_added": 3}]}),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "pull_request_diffstat", config)

    assert not output.errors
    assert len(output.records) == 1
    assert output.records[0].record.data["pr_updated_on"] == updated
    assert output.state_messages, "an incremental child must emit state"
    state = output.state_messages[-1].state.stream.stream_state.__dict__
    stored = state["states"][0]["cursor"]["pr_updated_on"]
    assert stored.startswith("2026-06-20T10:00:00"), f"the stamped parent date is what the cursor stores: {state}"
    # The parent's own state is what a later sync resumes from. The CDK writes
    # it in its own datetime format, so the instant is what must match.
    resumed = state["parent_state"]["pull_requests"]["state"]["updated_on"]
    assert _instant(resumed) == _instant(updated), f"parent state must carry the listed PR's date: {state}"


@freezegun.freeze_time(_FROZEN)
def test_a_resumed_sync_asks_for_less_than_the_first(http_mocker: HttpMocker) -> None:
    """The start date is a floor paid once. The first run asks for the whole
    window; a run carrying state asks only for what changed since — which is
    what makes a floor of one or two years affordable on a daily schedule.

    Both halves are needed for this: the fan-out parent holds a cursor so there
    IS state, and the child holds one plus `incremental_dependency` so the state
    is persisted. Drop either and the parent restarts at the floor every sync.
    """
    config = BitbucketCloudConfigBuilder().build()  # start date 2026-06-01
    updated = "2026-06-20T10:00:00.000000+00:00"

    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        _pr_listing(31, updated),
    )
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests/31/diffstat", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps({"values": [{"status": "modified", "new": {"path": "a.txt"}, "lines_added": 1}]}),
            status_code=200,
        ),
    )

    def _sync(state):
        return read_stream(_CONNECTOR, "pull_request_diffstat", config, state=state)

    first = _sync(None)
    assert not first.errors
    resumed = _sync([m.state for m in first.state_messages][-1:])
    assert not resumed.errors, f"a resumed sync must not fail: {resumed.errors}"

    asked = [unquote_plus(str(r.url)) for r in http_mocker._mocker.request_history if "/pullrequests?" in str(r.url)]
    assert 'updated_on >= "2026-06-01' in asked[0], f"first run starts at the floor: {asked[0]}"
    assert 'updated_on >= "2026-06-20T09' in asked[-1], (
        f"a resumed run starts at stored state, not the floor: {asked[-1]}"
    )


def _repo_named(slug: str) -> dict[str, Any]:
    return {
        "uuid": f"{{r-{slug}}}",
        "slug": slug,
        "full_name": f"acme/{slug}",
        "updated_on": "2026-06-20T10:00:00.000000+00:00",
        "mainbranch": {"name": "main"},
        "workspace": {"slug": "acme", "uuid": "{w-1}"},
        "links": {"clone": [{"name": "https", "href": f"https://bitbucket.org/acme/{slug}.git"}]},
    }


@freezegun.freeze_time(_FROZEN)
def test_a_repository_matching_an_exclusion_pattern_is_not_collected(http_mocker: HttpMocker) -> None:
    """A workspace can carry thousands of mirrors whose `updated_on` moves
    without anyone committing. The operator names them by pattern; the vendor
    cannot, so the listing is filtered before a repository becomes a partition
    and before its clone is ever asked for."""
    config = BitbucketCloudConfigBuilder().build()
    config["bitbucket_exclude_repositories"] = [r"\.rospecs$", r"\.vhispecs$"]
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "values": [
                        _repo_named("app"),
                        _repo_named("plocate.rospecs"),
                        _repo_named("c4core.vhispecs"),
                        _repo_named("rospecs-tooling"),
                    ]
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "repositories", config)

    assert not output.errors
    kept = sorted(r.record.data["slug"] for r in output.records)
    # `rospecs-tooling` survives: the pattern is anchored, not a substring.
    assert kept == ["app", "rospecs-tooling"], kept


@freezegun.freeze_time(_FROZEN)
def test_every_repository_is_collected_when_no_pattern_is_configured(http_mocker: HttpMocker) -> None:
    """The field is optional and silence means collect everything — an empty
    pattern list must not compile into a regex that matches every name."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps({"values": [_repo_named("app"), _repo_named("plocate.rospecs")]}), status_code=200
        ),
    )

    output = read_stream(_CONNECTOR, "repositories", config)

    assert not output.errors
    assert len(output.records) == 2


@freezegun.freeze_time(_FROZEN)
def test_an_excluded_repository_is_never_asked_of_the_proxy(http_mocker: HttpMocker) -> None:
    """Dropping the record is not the point — not cloning it is. A filtered
    repository must never become a partition, so the proxy is never asked to
    walk it and its clone never enters the cache."""
    config = BitbucketCloudConfigBuilder().build()
    config["bitbucket_exclude_repositories"] = [r"\.rospecs$"]
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps({"values": [_repo_named("app"), _repo_named("plocate.rospecs")]}), status_code=200
        ),
    )
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/commits", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"items": [], "next_page_token": None}), status_code=200),
    )

    output = read_stream(_CONNECTOR, "commits", config)

    assert not output.errors
    walked = [unquote_plus(r.url) for r in http_mocker._mocker.request_history if "/v1/commits" in r.url]
    assert walked, "the kept repository was never walked"
    assert all("acme/app.git" in u for u in walked), walked
    assert not any("rospecs" in u for u in walked), walked


def _commit_row(sha: str, committed: str) -> dict[str, Any]:
    return {
        "sha": sha,
        "message": "feat: x",
        "authored_date": committed,
        "committed_date": committed,
        "author_name": "Dev",
        "author_email": "dev@example.com",
        "committer_name": "Dev",
        "committer_email": "dev@example.com",
        "parent_hashes": [],
        "is_merge": False,
        "additions": 1,
        "deletions": 0,
        "changed_files": 1,
        "is_in_default_branch": True,
        "patch_id": None,
    }


def _commits_page(*rows: dict[str, Any], next_page_token: str | None) -> HttpResponse:
    return HttpResponse(body=json.dumps({"items": list(rows), "next_page_token": next_page_token}), status_code=200)


@freezegun.freeze_time(_FROZEN)
def test_a_superseded_snapshot_restarts_the_walk_from_the_last_commit_seen(http_mocker: HttpMocker) -> None:
    """Mid-walk the proxy answers 409: the snapshot the page token points into
    is gone. The partition must not die on it — the walk restarts from the
    first page, narrowed to the last committed_date already seen, so nothing
    before it is fetched twice and nothing after it is lost."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_repo_with_clone()]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/commits", query_params=ANY_QUERY_PARAMS),
        [
            _commits_page(
                _commit_row("a" * 40, "2026-06-10T10:00:00+0000"),
                _commit_row("b" * 40, "2026-06-11T10:00:00+0000"),
                next_page_token="gen1-page2",
            ),
            HttpResponse(body=json.dumps({"error": "snapshot changed"}), status_code=409),
            _commits_page(_commit_row("c" * 40, "2026-06-12T10:00:00+0000"), next_page_token=None),
        ],
    )

    output = read_stream(_CONNECTOR, "commits", config, sync_mode=SyncMode.incremental)

    assert not output.errors
    assert [r.record.data["sha"] for r in output.records] == ["a" * 40, "b" * 40, "c" * 40]
    calls = [unquote_plus(r.url) for r in http_mocker._mocker.request_history if "/v1/commits" in r.url]
    assert len(calls) == 3, calls
    assert "page_token=gen1-page2" in calls[1], calls[1]
    assert "page_token" not in calls[2], f"the restart must begin from the first page: {calls[2]}"
    assert "since=2026-06-11T10:00:00" in calls[2], f"narrowed to the last committed_date seen: {calls[2]}"
    assert_records_conform(output.records, _CONNECTOR, "commits", strict=True)


def _listing_requests(mocker: HttpMocker, url_prefix: str) -> list[dict[str, list[str]]]:
    """The decoded query of every request to a listing, in the order they were made."""
    return [
        parse_qs(urlparse(r.url).query)
        for r in mocker._mocker.request_history
        if r.url.startswith(url_prefix) and "/pullrequests/" not in r.url[len(url_prefix) :]
    ]


def _keyset_bound(query: dict[str, list[str]], key: str) -> str:
    """The value the page asks to start past, for the immutable key the listing walks by."""
    clauses = [c.strip() for c in query["q"][0].split(" AND ")]
    bounds = [c for c in clauses if c.startswith(f"{key} >")]
    assert len(bounds) == 1, f"one {key} bound per page: {clauses}"
    return bounds[0].split(">", 1)[1].strip().strip('"')


@freezegun.freeze_time(_FROZEN)
def test_the_repository_listing_walks_by_created_on_not_by_page_number(http_mocker: HttpMocker) -> None:
    """The vendor pages by number over an order the walk itself can move: a
    repository updated after its page was fetched slides the rest back one
    position and the first item of the next page is never fetched. Ordered by
    the immutable created_on and bounded by the previous page's last value, no
    position can move. The bound comes from the raw page, so a page whose last
    item the exclusion pattern drops still advances; an empty page ends the
    walk even when the vendor still offers a next link."""
    config = BitbucketCloudConfigBuilder().build()
    config["bitbucket_exclude_repositories"] = [r"\.rospecs$"]
    listing = f"{_REPOS_URL}?pagelen=100&sort=created_on"
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        [
            HttpResponse(
                body=json.dumps(
                    {
                        "next": f"{listing}&page=2",
                        "values": [
                            _repo_named("app") | {"created_on": "2026-01-01T00:00:00.000000+00:00"},
                            _repo_named("plocate.rospecs") | {"created_on": "2026-02-01T00:00:00.000000+00:00"},
                        ],
                    }
                ),
                status_code=200,
            ),
            HttpResponse(
                body=json.dumps(
                    {
                        "next": f"{listing}&page=3",
                        "values": [_repo_named("lib") | {"created_on": "2026-03-01T00:00:00.000000+00:00"}],
                    }
                ),
                status_code=200,
            ),
            HttpResponse(body=json.dumps({"next": f"{listing}&page=4", "values": []}), status_code=200),
        ],
    )

    output = read_stream(_CONNECTOR, "repositories", config)

    assert not output.errors
    assert sorted(r.record.data["slug"] for r in output.records) == ["app", "lib"]
    requests = _listing_requests(http_mocker, _REPOS_URL)
    assert len(requests) == 3, f"three pages asked, the empty one ending the walk: {requests}"
    assert all(q["sort"] == ["created_on"] for q in requests), requests
    assert all("page" not in q for q in requests), f"no page number may reach the vendor: {requests}"
    assert [_keyset_bound(q, "created_on") for q in requests] == [
        "1970-01-01T00:00:00+00:00",
        "2026-02-01T00:00:00.000000+00:00",
        "2026-03-01T00:00:00.000000+00:00",
    ], requests
    assert all('updated_on >= "2026-06-01' in q["q"][0] for q in requests), requests


@freezegun.freeze_time(_FROZEN)
def test_the_pull_request_listing_walks_by_id_from_the_cursor_with_no_upper_bound(http_mocker: HttpMocker) -> None:
    """Same walk for the requests of one repository, on the integer id the
    vendor assigns once, from the cursor up with no upper bound: the request
    reads no clock, so every stream that shares the listing builds the same
    URL whatever hour it starts in."""
    config = BitbucketCloudConfigBuilder().build()
    prs_url = f"{BB_URL}/repositories/acme/app/pullrequests"
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(prs_url, query_params=ANY_QUERY_PARAMS),
        [
            HttpResponse(
                body=json.dumps({"next": f"{prs_url}?page=2", "values": [_pr(1, author=None), _pr(2, author=None)]}),
                status_code=200,
            ),
            HttpResponse(body=json.dumps({"values": [_pr(3, author=None)]}), status_code=200),
        ],
    )

    output = read_stream(_CONNECTOR, "pull_requests", config, sync_mode=SyncMode.incremental)

    assert not output.errors
    assert sorted(r.record.data["id"] for r in output.records) == [1, 2, 3]
    requests = _listing_requests(http_mocker, prs_url)
    assert len(requests) == 2, requests
    assert all(q["sort"] == ["id"] for q in requests), requests
    assert all("page" not in q for q in requests), requests
    assert [_keyset_bound(q, "id") for q in requests] == ["0", "2"], requests
    for q in requests:
        clauses = [c.strip() for c in q["q"][0].split(" AND ")]
        assert any(c.startswith('updated_on >= "2026-06-01') for c in clauses), clauses
        assert not any(c.startswith("updated_on <") for c in clauses), f"no upper bound: {clauses}"


class _KeysetVendor:
    """A listing that answers what the request actually asked: it filters on the
    bounds carried in `q`, orders by the requested `sort`, cuts one page and
    rejects a page number. `on_page` runs after each page is served, so a test
    can move an item under the walk the way a push does."""

    def __init__(
        self, items: list[dict[str, Any]], *, key: str, pagelen: int, on_page: Callable[[int], None] | None = None
    ) -> None:
        self.items = items
        self.key = key
        self.pagelen = pagelen
        self.on_page = on_page
        self.served: list[list[Any]] = []

    def __call__(self, request: Any, context: Any) -> dict[str, Any]:
        query = parse_qs(urlparse(request.url).query)
        assert "page" not in query, f"a keyset walk may not ask for a page number: {query}"
        bound = _keyset_bound(query, self.key)
        lower, upper = _updated_on_window(query)

        eligible = [item for item in self.items if self._in_window(item, lower, upper) and self._past(item, bound)]
        eligible.sort(key=lambda item: item[query["sort"][0]])
        page = [dict(item) for item in eligible[: self.pagelen]]
        rest = eligible[self.pagelen :]

        self.served.append([item[self.key] for item in page])
        if self.on_page is not None:
            self.on_page(len(self.served))

        body: dict[str, Any] = {"values": page}
        if rest:
            body["next"] = f"{request.url}&page={len(self.served) + 1}"
        return body

    def _in_window(self, item: dict[str, Any], lower: str, upper: str | None) -> bool:
        updated = _instant(item["updated_on"])
        return updated >= _bound(lower) and (upper is None or updated < _bound(upper))

    def _past(self, item: dict[str, Any], bound: str) -> bool:
        if self.key == "id":
            return item["id"] > int(bound)
        return _instant(item[self.key]) > _instant(bound)


def _bound(stamp: str) -> datetime:
    """A bound as the vendor receives it: the configured start date carries no
    time of day, every other bound is a full instant."""
    if len(stamp) == len("2026-01-01"):
        return _instant(f"{stamp}T00:00:00+00:00")
    return _instant(stamp)


def _updated_on_window(query: dict[str, list[str]]) -> tuple[str, str | None]:
    """The window a listing asked for, as the `q` filter expresses it."""
    clauses = [c.strip() for c in query["q"][0].split(" AND ")]
    lower = next(c for c in clauses if c.startswith("updated_on >=")).split('"')[1]
    upper = [c for c in clauses if c.startswith("updated_on <")]
    return lower, (upper[0].split('"')[1] if upper else None)


def _repos_created_hourly(count: int) -> list[dict[str, Any]]:
    return [
        _repo_named(f"r{i:03d}") | {"created_on": f"2026-01-{1 + i // 24:02d}T{i % 24:02d}:00:00.000000+00:00"}
        for i in range(count)
    ]


@freezegun.freeze_time(_FROZEN)
def test_a_repository_pushed_mid_walk_cannot_hide_another_repository(http_mocker: HttpMocker) -> None:
    """The loss a page-number walk suffers: a repository pushed after its page
    was fetched moves to the end of an updated_on order, every repository behind
    it slides back one position, and the first of the next page is never
    fetched. The bound is created_on, which a push does not move, so the second
    page is answered from the bound alone and every repository is listed once."""
    config = BitbucketCloudConfigBuilder().build()
    repos = _repos_created_hourly(250)

    def push_a_listed_repository(pages_served: int) -> None:
        if pages_served == 1:
            repos[3]["updated_on"] = "2026-06-30T12:00:00.000000+00:00"

    vendor = _KeysetVendor(repos, key="created_on", pagelen=100, on_page=push_a_listed_repository)
    http_mocker._mocker.get(_REPOS_URL, json=vendor)

    output = read_stream(_CONNECTOR, "repositories", config)

    assert not output.errors
    listed = sorted(r.record.data["slug"] for r in output.records)
    assert listed == sorted(r["slug"] for r in repos), "every repository once, none lost, none twice"
    assert [len(page) for page in vendor.served] == [100, 100, 50]


@freezegun.freeze_time(_FROZEN)
def test_a_created_on_tie_across_a_page_edge_drops_the_second_repository(http_mocker: HttpMocker) -> None:
    """The accepted cost of the strict bound: two repositories created in the
    same microsecond and split by a page edge leave the second past the bound
    the first set. `>=` would trade this for a walk that cannot leave a page of
    ties."""
    config = BitbucketCloudConfigBuilder().build()
    repos = _repos_created_hourly(101)
    repos[100]["created_on"] = repos[99]["created_on"]

    vendor = _KeysetVendor(repos, key="created_on", pagelen=100)
    http_mocker._mocker.get(_REPOS_URL, json=vendor)

    output = read_stream(_CONNECTOR, "repositories", config)

    assert not output.errors
    listed = sorted(r.record.data["slug"] for r in output.records)
    assert listed == sorted(r["slug"] for r in repos[:100]), "the tied repository past the page edge is not listed"


def test_a_pull_request_updated_mid_walk_is_listed_now_when_its_page_is_ahead_and_next_sync_when_behind(
    http_mocker: HttpMocker,
) -> None:
    """A request updated while the walk runs is listed by this walk when its
    page is still ahead, and the cursor closes at that update. One whose page
    was already served keeps its old row this walk; the next sync's window
    opens one lookback below the cursor and lists it updated. A repository's
    walk is minutes, the lookback an hour."""
    config = BitbucketCloudConfigBuilder().build()
    prs_url = f"{BB_URL}/repositories/acme/app/pullrequests"
    prs = [
        _pr(i, author=None) | {"updated_on": f"2026-06-{10 + i // 10:02d}T{i % 10:02d}:00:00.000000+00:00"}
        for i in range(1, 121)
    ]
    edited = "2026-07-01T05:00:00.000000+00:00"

    def edit_one_request_behind_the_walk_and_one_ahead(pages_served: int) -> None:
        if pages_served == 1:
            prs[9]["updated_on"] = edited
            prs[99]["updated_on"] = edited

    vendor = _KeysetVendor(prs, key="id", pagelen=50, on_page=edit_one_request_behind_the_walk_and_one_ahead)
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker._mocker.get(prs_url, json=vendor)

    with freezegun.freeze_time("2026-07-01T00:00:00Z"):
        first = read_stream(_CONNECTOR, "pull_requests", config, sync_mode=SyncMode.incremental)

    assert not first.errors
    first_rows = {r.record.data["id"]: r.record.data for r in first.records}
    assert sorted(first_rows) == list(range(1, 121)), "every request is listed once"
    assert _instant(first_rows[100]["updated_on"]) == _instant(edited), "its page was ahead: listed updated"
    assert _instant(first_rows[10]["updated_on"]) == _instant("2026-06-11T00:00:00Z"), (
        "its page was already served: this walk keeps the old row"
    )

    pages_of_the_first_sync = len(vendor.served)
    state = [m.state for m in first.state_messages][-1:]
    with freezegun.freeze_time("2026-07-02T00:00:00Z"):
        second = read_stream(_CONNECTOR, "pull_requests", config, state=state, sync_mode=SyncMode.incremental)

    assert not second.errors
    second_rows = {r.record.data["id"]: r.record.data for r in second.records}
    assert {10, 100} <= set(second_rows), f"the next sync lists both edited requests: {sorted(second_rows)}"
    assert _instant(second_rows[10]["updated_on"]) == _instant(edited), "the request behind the walk arrives updated"

    resumed = _listing_requests(http_mocker, prs_url)[pages_of_the_first_sync]
    lower, upper = _updated_on_window(resumed)
    assert _instant(lower) == _instant("2026-07-01T04:00:00Z"), f"the cursor minus the PT1H lookback: {lower}"
    assert upper is None, f"no upper bound: {upper}"
    assert _keyset_bound(resumed, "id") == "0", "the resumed walk still opens at the bottom of the id range"


def _repository_listing_bounds(mocker: HttpMocker) -> list[str]:
    """The `updated_on >= "<bound>"` value of every repository listing request."""
    bounds = []
    listing_path = urlparse(_REPOS_URL).path
    for request in mocker._mocker.request_history:
        parsed = urlparse(request.url)
        if parsed.path.rstrip("/") != listing_path:
            continue
        q = parse_qs(parsed.query).get("q", [""])[0]
        bounds.append(q.split('"')[1] if '"' in q else "<unbounded>")
    return bounds


@freezegun.freeze_time(_FROZEN)
def test_a_resumed_commits_sync_lists_repositories_from_one_window_before_the_saved_cursor(
    http_mocker: HttpMocker,
) -> None:
    """The repository listing is what fans a commits sync out to one proxy walk
    per repository. A first run bounds it by the start date; a run carrying
    state bounds it by the newest repository update it saw, one lookback window
    earlier, so a repository nobody has pushed to since is neither listed nor
    walked."""
    config = BitbucketCloudConfigBuilder().build()
    repo_updated = "2026-06-20T10:00:00+00:00"
    one_window_before = "2026-06-19T10:00:00+00:00"
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_repo_with_clone()]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/commits", query_params=ANY_QUERY_PARAMS),
        _commits_page(_commit_row("a" * 40, "2026-06-15T10:00:00+00:00"), next_page_token=None),
    )

    first = read_stream(_CONNECTOR, "commits", config, sync_mode=SyncMode.incremental)

    assert not first.errors
    assert [_instant(b) for b in _repository_listing_bounds(http_mocker)] == [_instant("2026-06-01T00:00:00+00:00")]
    saved = first.state_messages[-1].state.stream.stream_state.__dict__
    parent = saved["parent_state"]["repositories"]["state"]["updated_on"]
    assert _instant(parent) == _instant(repo_updated), f"the parent cursor must follow the listing: {saved}"

    resume_mocker = HttpMocker()
    with resume_mocker:
        resume_mocker.get(
            HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
            HttpResponse(body=json.dumps({"values": [_repo_with_clone()]}), status_code=200),
        )
        resume_mocker.get(
            HttpRequest(f"{PROXY_URL}/v1/commits", query_params=ANY_QUERY_PARAMS), _commits_page(next_page_token=None)
        )

        second = read_stream(
            _CONNECTOR,
            "commits",
            config,
            state=[m.state for m in first.state_messages][-1:],
            sync_mode=SyncMode.incremental,
        )

        assert not second.errors
        bounds = _repository_listing_bounds(resume_mocker)
        assert bounds, "the resumed run must list repositories"
        assert all(_instant(b) == _instant(one_window_before) for b in bounds), bounds


def _branches_page(*rows: dict[str, Any]) -> HttpResponse:
    return HttpResponse(body=json.dumps({"items": list(rows), "next_page_token": None}), status_code=200)


def _branch_row(name: str, committed: str, *, is_default: bool = False) -> dict[str, Any]:
    return {"name": name, "head_sha": "b" * 40, "head_committed_date": committed, "is_default": is_default}


@freezegun.freeze_time(_FROZEN)
def test_a_resumed_branches_sync_lists_repositories_from_one_window_before_the_saved_cursor(
    http_mocker: HttpMocker,
) -> None:
    """A head moves on a push and a push is what moves the repository's
    updated_on, so a resumed branches sync walks only the repositories pushed
    to since one lookback window before the newest update it saw, and every
    head of such a repository is re-read — the cursor bounds the listing, not
    the heads, so a head reset below it still lands."""
    config = BitbucketCloudConfigBuilder().build()
    one_window_before = "2026-06-19T10:00:00+00:00"
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [_repo_with_clone()]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/branches", query_params=ANY_QUERY_PARAMS),
        _branches_page(_branch_row("main", "2026-06-15T10:00:00+00:00", is_default=True)),
    )

    first = read_stream(_CONNECTOR, "branches", config, sync_mode=SyncMode.incremental)

    assert not first.errors
    assert [_instant(b) for b in _repository_listing_bounds(http_mocker)] == [_instant("2026-06-01T00:00:00+00:00")]
    saved = first.state_messages[-1].state.stream.stream_state.__dict__
    parent = saved["parent_state"]["repositories"]["state"]["updated_on"]
    assert _instant(parent) == _instant("2026-06-20T10:00:00+00:00"), (
        f"the parent cursor must follow the listing: {saved}"
    )

    resume_mocker = HttpMocker()
    with resume_mocker:
        resume_mocker.get(
            HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
            HttpResponse(body=json.dumps({"values": [_repo_with_clone()]}), status_code=200),
        )
        resume_mocker.get(
            HttpRequest(f"{PROXY_URL}/v1/branches", query_params=ANY_QUERY_PARAMS),
            _branches_page(
                _branch_row("main", "2026-06-10T10:00:00+00:00", is_default=True),
                _branch_row("release", "2026-06-16T10:00:00+00:00"),
            ),
        )

        second = read_stream(
            _CONNECTOR,
            "branches",
            config,
            state=[m.state for m in first.state_messages][-1:],
            sync_mode=SyncMode.incremental,
        )

        assert not second.errors
        bounds = _repository_listing_bounds(resume_mocker)
        assert bounds, "the resumed run must list repositories"
        assert all(_instant(b) == _instant(one_window_before) for b in bounds), bounds
        heads = {r.record.data["name"]: r.record.data["head_committed_date"] for r in second.records}
        assert heads == {"main": "2026-06-10T10:00:00+00:00", "release": "2026-06-16T10:00:00+00:00"}, (
            f"every head of a pushed repository is re-read, a reset one included: {heads}"
        )
        asked = [r.qs for r in resume_mocker._mocker.request_history if "/v1/branches" in str(r.url)]
        assert asked and all("since" not in q and "until" not in q for q in asked), (
            f"the proxy lists every head: {asked}"
        )


@freezegun.freeze_time(_FROZEN)
def test_a_future_dated_head_never_stops_a_later_branches_sync(http_mocker: HttpMocker) -> None:
    """A head's date is whatever the pusher's clock said. Were it the cursor, a
    future one would close every later slice — for its own repository and for
    every repository that starts from the global value. The cursor reads the
    vendor's update time instead, so the next sync still asks for both the
    repository holding the future head and one it has never seen."""
    config = BitbucketCloudConfigBuilder().build()
    app, lib = _repo_named("app"), _repo_named("lib") | {"updated_on": "2026-06-25T10:00:00.000000+00:00"}
    http_mocker.get(
        HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": [app]}), status_code=200),
    )
    http_mocker.get(
        HttpRequest(f"{PROXY_URL}/v1/branches", query_params=ANY_QUERY_PARAMS),
        _branches_page(_branch_row("main", "2099-01-01T00:00:00+00:00", is_default=True)),
    )

    first = read_stream(_CONNECTOR, "branches", config, sync_mode=SyncMode.incremental)

    assert not first.errors
    saved = json.dumps(first.state_messages[-1].state.stream.stream_state.__dict__)
    assert "2099" not in saved, f"the head's date leaked into state: {saved}"

    resume_mocker = HttpMocker()
    with resume_mocker:
        resume_mocker.get(
            HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS),
            HttpResponse(body=json.dumps({"values": [app, lib]}), status_code=200),
        )
        resume_mocker.get(
            HttpRequest(f"{PROXY_URL}/v1/branches", query_params=ANY_QUERY_PARAMS),
            _branches_page(_branch_row("main", "2026-06-24T10:00:00+00:00", is_default=True)),
        )

        second = read_stream(
            _CONNECTOR,
            "branches",
            config,
            state=[m.state for m in first.state_messages][-1:],
            sync_mode=SyncMode.incremental,
        )

        assert not second.errors
        asked = sorted(
            parse_qs(urlparse(r.url).query)["repo"][0]
            for r in resume_mocker._mocker.request_history
            if "/v1/branches" in str(r.url)
        )
        assert asked == ["https://bitbucket.org/acme/app.git", "https://bitbucket.org/acme/lib.git"], (
            f"both repositories must be asked for heads: {asked}"
        )


@freezegun.freeze_time(_FROZEN)
def test_a_resumed_pull_requests_sync_lists_repositories_from_one_window_before_the_saved_cursor(
    http_mocker: HttpMocker,
) -> None:
    """The pull-request listing costs one request per repository it visits, so
    the repository cursor persists in this stream's state and a resumed run
    visits only the repositories pushed to since one lookback window before
    the newest update it saw. The parent copy the children read is bounded the
    same way, one level deeper in their state."""
    config = BitbucketCloudConfigBuilder().build()
    one_window_before = "2026-06-19T10:00:00+00:00"
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
        _pr_listing(7, "2026-06-15T10:00:00.000000+00:00"),
    )

    first = read_stream(_CONNECTOR, "pull_requests", config, sync_mode=SyncMode.incremental)

    assert not first.errors
    assert [_instant(b) for b in _repository_listing_bounds(http_mocker)] == [_instant("2026-06-01T00:00:00+00:00")]
    saved = first.state_messages[-1].state.stream.stream_state.__dict__
    parent = saved["parent_state"]["repositories"]["state"]["updated_on"]
    assert _instant(parent) == _instant(_repo()["updated_on"]), f"the repository cursor must persist: {saved}"

    resume_mocker = HttpMocker()
    with resume_mocker:
        resume_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
        resume_mocker.get(
            HttpRequest(f"{BB_URL}/repositories/acme/app/pullrequests", query_params=ANY_QUERY_PARAMS),
            HttpResponse(body=json.dumps({"values": []}), status_code=200),
        )

        second = read_stream(
            _CONNECTOR,
            "pull_requests",
            config,
            state=[m.state for m in first.state_messages][-1:],
            sync_mode=SyncMode.incremental,
        )

        assert not second.errors
        bounds = _repository_listing_bounds(resume_mocker)
        assert bounds, "the resumed run must list repositories"
        assert all(_instant(b) == _instant(one_window_before) for b in bounds), bounds


@freezegun.freeze_time(_FROZEN)
def test_a_resumed_pipelines_sync_lists_repositories_from_one_window_before_the_saved_cursor(
    http_mocker: HttpMocker,
) -> None:
    """Same bound for the pipeline listing: one request per repository visited,
    so a resumed run visits only the repositories pushed to since one lookback
    window before the newest update it saw."""
    config = BitbucketCloudConfigBuilder().build()
    one_window_before = "2026-06-19T10:00:00+00:00"
    pipelines_url = f"{BB_URL}/repositories/acme/app/pipelines/"
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(pipelines_url, query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": []}), status_code=200),
    )

    first = read_stream(_CONNECTOR, "pipelines", config, sync_mode=SyncMode.incremental)

    assert not first.errors
    assert [_instant(b) for b in _repository_listing_bounds(http_mocker)] == [_instant("2026-06-01T00:00:00+00:00")]
    saved = first.state_messages[-1].state.stream.stream_state.__dict__
    parent = saved["parent_state"]["repositories"]["state"]["updated_on"]
    assert _instant(parent) == _instant(_repo()["updated_on"]), f"the repository cursor must persist: {saved}"

    resume_mocker = HttpMocker()
    with resume_mocker:
        resume_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
        resume_mocker.get(
            HttpRequest(pipelines_url, query_params=ANY_QUERY_PARAMS),
            HttpResponse(body=json.dumps({"values": []}), status_code=200),
        )

        second = read_stream(
            _CONNECTOR,
            "pipelines",
            config,
            state=[m.state for m in first.state_messages][-1:],
            sync_mode=SyncMode.incremental,
        )

        assert not second.errors
        bounds = _repository_listing_bounds(resume_mocker)
        assert bounds, "the resumed run must list repositories"
        assert all(_instant(b) == _instant(one_window_before) for b in bounds), bounds


_NINE_DIGIT_STAMP = "2026-06-25T10:00:00.123456789Z"
_SIX_DIGIT_STAMP = "2026-06-25T10:00:00.123456Z"


def _cursor_update_skipped(output) -> list[str]:
    return [m.log.message for m in output.logs if "Skipping cursor update" in m.log.message]


@freezegun.freeze_time(_FROZEN)
@pytest.mark.parametrize(
    ("stamps", "changed_on"),
    [
        pytest.param({}, _SIX_DIGIT_STAMP, id="created"),
        pytest.param(
            {"run_creation_date": "2026-06-26T09:00:00.123456789Z"}, "2026-06-26T09:00:00.123456Z", id="rerun-started"
        ),
        pytest.param(
            {"run_creation_date": _NINE_DIGIT_STAMP, "completed_on": "2026-06-25T10:05:00.987654321Z"},
            "2026-06-25T10:05:00.987654Z",
            id="completed",
        ),
    ],
)
def test_the_latest_stamp_of_a_pipeline_becomes_its_change_stamp_and_the_cursor(
    http_mocker: HttpMocker, stamps: dict[str, str], changed_on: str
) -> None:
    """A pipeline names no update time. A rerun moves its run creation date and a
    finished run sets its completion date, so the latest of these and the creation
    date is when it last changed. The vendor stamps to the nanosecond; a cursor
    that cannot read the stamp never moves, and every later sync walks the whole
    history again. The stamp is cut to the precision the cursor reads."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(f"{BB_URL}/repositories/acme/app/pipelines/", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "values": [
                        {
                            "uuid": "{p-1}",
                            "build_number": 42,
                            "state": {"name": "COMPLETED", "result": {"name": "SUCCESSFUL"}},
                            "created_on": _NINE_DIGIT_STAMP,
                            "target": {"ref_name": "main"},
                            "trigger": {"name": "SCHEDULE"},
                            **stamps,
                        }
                    ]
                }
            ),
            status_code=200,
        ),
    )

    output = read_stream(_CONNECTOR, "pipelines", config, sync_mode=SyncMode.incremental)

    assert not output.errors
    (row,) = (r.record.data for r in output.records)
    assert row["created_on"] == _SIX_DIGIT_STAMP
    assert row["changed_on"] == changed_on
    assert not _cursor_update_skipped(output), _cursor_update_skipped(output)
    saved = json.dumps(output.state_messages[-1].state.stream.stream_state.__dict__)
    assert changed_on[:19] in saved, f"the change stamp must become the cursor: {saved}"
    assert_records_conform(output.records, _CONNECTOR, "pipelines", strict=True)


_PIPELINES_URL = f"{BB_URL}/repositories/acme/app/pipelines/"
_DEPLOYMENTS_URL = f"{BB_URL}/repositories/acme/app/deployments/"
_PRODUCTION = {"uuid": "{e-1}", "name": "Production", "environment_type": {"name": "Production"}}


def _values_page(*rows: dict[str, Any]) -> HttpResponse:
    return HttpResponse(body=json.dumps({"values": list(rows)}), status_code=200)


def _deployment(
    uuid: str,
    *,
    created_on: str,
    last_update_time: str | None,
    state: dict[str, Any],
    version: int = 1,
    environment: dict[str, Any] | None = None,
) -> dict[str, Any]:
    row: dict[str, Any] = {
        "uuid": uuid,
        "created_on": created_on,
        "state": state,
        "version": version,
        "environment": environment or _PRODUCTION,
        "deployable": {"commit": {"hash": "a" * 12}, "pipeline": {"uuid": "{p-1}"}},
    }
    if last_update_time is not None:
        row["last_update_time"] = last_update_time
    return row


def _emitted(output) -> dict[str, dict[str, Any]]:
    return {r.record.data["uuid"]: r.record.data for r in output.records}


@freezegun.freeze_time(_FROZEN)
@pytest.mark.parametrize(
    ("last_update_time", "cursor"),
    [
        pytest.param("2026-06-25T10:05:00.123456789Z", "2026-06-25T10:05:00.123456", id="last-update-time"),
        pytest.param(None, "2026-06-25T10:00:00.123456", id="falls-back-to-created-on"),
    ],
)
def test_a_deployment_stamped_with_nine_fractional_digits_is_kept_and_its_last_update_becomes_the_cursor(
    http_mocker: HttpMocker, last_update_time: str | None, cursor: str
) -> None:
    """Deployments are bounded on the client by their last update, so an
    unreadable stamp would both fail to advance the cursor and leave the bound
    unable to place the row. Both stamps are cut before the bound reads them, and
    a deployment that names no last update is placed by its creation."""
    config = BitbucketCloudConfigBuilder().build()
    row = _deployment(
        "{d-1}",
        created_on=_NINE_DIGIT_STAMP,
        last_update_time=last_update_time,
        state={"name": "COMPLETED", "status": {"name": "SUCCESSFUL"}},
    )
    row["deployable"]["created_on"] = row.pop("created_on")
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(HttpRequest(_DEPLOYMENTS_URL, query_params=ANY_QUERY_PARAMS), _values_page(row))

    output = read_stream(_CONNECTOR, "deployments", config, sync_mode=SyncMode.incremental)

    assert not output.errors
    assert [r.record.data["created_on"] for r in output.records] == [_SIX_DIGIT_STAMP]
    assert [r.record.data["last_update_time"] for r in output.records] == [f"{cursor}Z"]
    assert not _cursor_update_skipped(output), _cursor_update_skipped(output)
    saved = json.dumps(output.state_messages[-1].state.stream.stream_state.__dict__)
    assert cursor in saved, f"the deployment's last update must become the cursor: {saved}"
    assert_records_conform(output.records, _CONNECTOR, "deployments", strict=True)


@freezegun.freeze_time(_FROZEN)
def test_a_deployment_whose_state_changes_after_the_cursor_passed_its_creation_is_read_again(
    http_mocker: HttpMocker,
) -> None:
    """A manual deploy step creates its deployment as a placeholder and runs it
    later, after newer deployments in the repository have moved the cursor past
    the placeholder's creation. The run changes its state, and the next sync must
    carry that outcome to bronze."""
    config = BitbucketCloudConfigBuilder().build()
    manual = {"uuid": "{d-manual}", "created_on": "2026-06-10T10:00:00.000000000Z"}
    newer = _deployment(
        "{d-newer}",
        created_on="2026-06-20T10:00:00.000000000Z",
        last_update_time="2026-06-20T10:05:00.000000000Z",
        state={"name": "COMPLETED", "status": {"name": "SUCCESSFUL"}},
        version=3,
    )
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(_DEPLOYMENTS_URL, query_params=ANY_QUERY_PARAMS),
        _values_page(
            _deployment(**manual, last_update_time="2026-06-10T10:00:00.000000000Z", state={"name": "UNDEPLOYED"}),
            newer,
        ),
    )

    first = read_stream(_CONNECTOR, "deployments", config, sync_mode=SyncMode.incremental)

    assert not first.errors
    assert _emitted(first)["{d-manual}"]["state_name"] == "UNDEPLOYED"

    resume_mocker = HttpMocker()
    with resume_mocker:
        resume_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
        resume_mocker.get(
            HttpRequest(_DEPLOYMENTS_URL, query_params=ANY_QUERY_PARAMS),
            _values_page(
                _deployment(
                    **manual,
                    last_update_time="2026-06-25T10:00:00.000000000Z",
                    state={"name": "COMPLETED", "status": {"name": "SUCCESSFUL"}},
                    version=4,
                ),
                newer,
            ),
        )

        second = read_stream(
            _CONNECTOR,
            "deployments",
            config,
            state=[m.state for m in first.state_messages][-1:],
            sync_mode=SyncMode.incremental,
        )

    assert not second.errors
    outcome = _emitted(second).get("{d-manual}")
    assert outcome is not None, "the run deployment must reach bronze again"
    assert (outcome["state_name"], outcome["state_status"], outcome["version"]) == ("COMPLETED", "SUCCESSFUL", 4)


@freezegun.freeze_time(_FROZEN)
def test_state_saved_on_created_on_rereads_deployments_from_the_start_date(http_mocker: HttpMocker) -> None:
    """State written while the cursor was created_on names no last update, so
    the first sync after the cursor moved reads from the start date: a deployment
    created and last updated before the saved cursor still reaches bronze, and
    the state the sync leaves is keyed on the last update."""
    config = BitbucketCloudConfigBuilder().build()
    saved_cursor = {"created_on": "2026-06-20T10:00:00.000000+0000"}
    saved = AirbyteStateMessage(
        type=AirbyteStateType.STREAM,
        stream=AirbyteStreamState(
            stream_descriptor=StreamDescriptor(name="deployments"),
            stream_state=AirbyteStateBlob(
                {
                    "use_global_cursor": False,
                    "states": [
                        {
                            "partition": {"parent_slice": {"workspace": "acme"}, "repo_full_name": "acme/app"},
                            "cursor": saved_cursor,
                        }
                    ],
                    "state": saved_cursor,
                    "lookback_window": 0,
                    "parent_state": {
                        "repositories": {
                            "use_global_cursor": False,
                            "states": [
                                {"partition": {"workspace": "acme"}, "cursor": {"updated_on": "2026-06-20T10:00:00Z"}}
                            ],
                            "state": {"updated_on": "2026-06-20T10:00:00Z"},
                            "lookback_window": 0,
                        }
                    },
                }
            ),
        ),
    )
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(_DEPLOYMENTS_URL, query_params=ANY_QUERY_PARAMS),
        _values_page(
            _deployment(
                "{d-1}",
                created_on="2026-06-10T10:00:00.000000000Z",
                last_update_time="2026-06-12T10:00:00.000000000Z",
                state={"name": "COMPLETED", "status": {"name": "FAILED"}},
            )
        ),
    )

    output = read_stream(_CONNECTOR, "deployments", config, state=[saved], sync_mode=SyncMode.incremental)

    assert not output.errors, output.errors
    assert list(_emitted(output)) == ["{d-1}"]
    left = output.state_messages[-1].state.stream.stream_state.__dict__
    assert "last_update_time" in left["state"], f"the new state must be keyed on the last update: {left}"


@freezegun.freeze_time(_FROZEN)
@pytest.mark.parametrize(
    ("environment", "expected"),
    [
        pytest.param(
            _PRODUCTION,
            {"environment_name": "Production", "environment_type": "Production", "version": 7},
            id="production",
        ),
        pytest.param(
            {"uuid": "{e-2}", "name": "eu-staging", "environment_type": {"name": "Staging"}},
            {"environment_name": "eu-staging", "environment_type": "Staging", "version": 7},
            id="staging",
        ),
        pytest.param(
            {"uuid": "{e-3}", "name": None, "environment_type": None},
            {"environment_name": "", "environment_type": "", "version": 7},
            id="unnamed",
        ),
    ],
)
def test_deployments_keep_the_environment_name_type_and_state_version(
    http_mocker: HttpMocker, environment: dict[str, Any], expected: dict[str, Any]
) -> None:
    """The list response embeds the environment, and its type is what separates
    production from staging; the version rises with each state change and keys
    one event per observed state downstream."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(_DEPLOYMENTS_URL, query_params=ANY_QUERY_PARAMS),
        _values_page(
            _deployment(
                "{d-1}",
                created_on="2026-06-20T10:00:00.000000000Z",
                last_update_time="2026-06-20T10:05:00.000000000Z",
                state={"name": "IN_PROGRESS"},
                version=7,
                environment=environment,
            )
        ),
    )

    output = read_stream(_CONNECTOR, "deployments", config, sync_mode=SyncMode.incremental)

    assert not output.errors
    (row,) = (r.record.data for r in output.records)
    assert {key: row.get(key) for key in expected} == expected
    _no_literal_none(output.records)
    assert_records_conform(output.records, _CONNECTOR, "deployments", strict=True)


@freezegun.freeze_time(_FROZEN)
@pytest.mark.parametrize(
    ("pipeline", "expected"),
    [
        pytest.param(
            {
                "state": {"name": "COMPLETED", "result": {"name": "SUCCESSFUL"}},
                "target": {
                    "type": "pipeline_pullrequest_target",
                    "source": "feature/login",
                    "destination": "main",
                    "selector": {"type": "pull-requests", "pattern": "**"},
                    "commit": {"hash": "b" * 12},
                },
                "trigger": {"name": "PUSH"},
                "run_number": 1,
            },
            {
                "target_type": "pipeline_pullrequest_target",
                "selector_type": "pull-requests",
                "selector_pattern": "**",
                "source_branch": "feature/login",
                "target_ref": "",
                "state_stage": "",
                "run_number": 1,
            },
            id="pull-request-target",
        ),
        pytest.param(
            {
                "state": {"name": "IN_PROGRESS", "stage": {"name": "PAUSED"}},
                "target": {
                    "type": "pipeline_ref_target",
                    "ref_name": "main",
                    "selector": {"type": "branches", "pattern": "main"},
                    "commit": {"hash": "c" * 12},
                },
                "trigger": {"name": "PUSH"},
                "run_number": 2,
            },
            {
                "target_type": "pipeline_ref_target",
                "selector_type": "branches",
                "selector_pattern": "main",
                "source_branch": "",
                "target_ref": "main",
                "state_stage": "PAUSED",
                "run_number": 2,
            },
            id="paused-rerun",
        ),
        pytest.param(
            {
                "state": {"name": "PENDING", "stage": None},
                "target": {
                    "type": "pipeline_ref_target",
                    "ref_name": "main",
                    "selector": {"type": "default", "pattern": None},
                    "commit": {"hash": "d" * 12},
                },
                "trigger": {"name": "PUSH"},
                "run_number": 1,
            },
            {
                "target_type": "pipeline_ref_target",
                "selector_type": "default",
                "selector_pattern": "",
                "source_branch": "",
                "target_ref": "main",
                "state_stage": "",
                "run_number": 1,
            },
            id="default-selector",
        ),
    ],
)
def test_pipelines_keep_the_selector_target_stage_and_attempt_of_each_run(
    http_mocker: HttpMocker, pipeline: dict[str, Any], expected: dict[str, Any]
) -> None:
    """The selector names the pipeline definition, the target says whether a push
    built a pull request and from which branch, the stage says a run is paused on
    a manual step, and the run number counts reruns of the same pipeline."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(_PIPELINES_URL, query_params=ANY_QUERY_PARAMS),
        _values_page(
            {
                "uuid": "{p-1}",
                "build_number": 42,
                "created_on": "2026-06-25T10:00:00.000000000Z",
                "run_creation_date": "2026-06-26T09:00:00.123456789Z",
                **pipeline,
            }
        ),
    )

    output = read_stream(_CONNECTOR, "pipelines", config)

    assert not output.errors
    (row,) = (r.record.data for r in output.records)
    assert {key: row.get(key) for key in expected} == expected
    assert row["run_creation_date"] == "2026-06-26T09:00:00.123456789Z"
    _no_literal_none(output.records)
    assert_records_conform(output.records, _CONNECTOR, "pipelines", strict=True)


_RUNNING = {"name": "IN_PROGRESS", "stage": {"name": "RUNNING"}}
_SUCCESSFUL = {"name": "COMPLETED", "result": {"name": "SUCCESSFUL"}}
_FAILED = {"name": "COMPLETED", "result": {"name": "FAILED"}}


def _pipeline(
    uuid: str,
    *,
    created_on: str,
    state: dict[str, Any],
    run_number: int = 1,
    run_creation_date: str | None = None,
    completed_on: str | None = None,
) -> dict[str, Any]:
    row: dict[str, Any] = {
        "uuid": uuid,
        "created_on": created_on,
        "run_number": run_number,
        "run_creation_date": run_creation_date or created_on,
        "state": state,
    }
    if completed_on is not None:
        row["completed_on"] = completed_on
    return row


def _next_page(*rows: dict[str, Any], page: int) -> HttpResponse:
    return HttpResponse(
        body=json.dumps({"values": list(rows), "next": f"{_PIPELINES_URL}?page={page}"}), status_code=200
    )


_CREATED = "2026-06-21T09:00:00.000000000Z"
_NEWER = _pipeline(
    "{p-newer}",
    created_on="2026-06-21T10:00:00.000000000Z",
    state=_SUCCESSFUL,
    completed_on="2026-06-21T10:05:00.000000000Z",
)
_OLDER = _pipeline(
    "{p-older}",
    created_on="2026-06-15T10:00:00.000000000Z",
    state=_SUCCESSFUL,
    completed_on="2026-06-15T10:05:00.000000000Z",
)


@freezegun.freeze_time(_FROZEN)
@pytest.mark.parametrize(
    ("synced", "changed", "expected"),
    [
        pytest.param(
            _pipeline("{p-1}", created_on=_CREATED, state=_FAILED, completed_on="2026-06-21T09:10:00.000000000Z"),
            _pipeline(
                "{p-1}",
                created_on=_CREATED,
                state=_SUCCESSFUL,
                run_number=2,
                run_creation_date="2026-06-22T08:00:00.000000000Z",
                completed_on="2026-06-22T08:05:00.000000000Z",
            ),
            (2, "COMPLETED", "SUCCESSFUL"),
            id="rerun",
        ),
        pytest.param(
            _pipeline("{p-1}", created_on=_CREATED, state=_FAILED, completed_on="2026-06-21T09:10:00.000000000Z"),
            _pipeline(
                "{p-1}",
                created_on=_CREATED,
                state=_RUNNING,
                run_number=2,
                run_creation_date="2026-06-22T08:00:00.000000000Z",
            ),
            (2, "IN_PROGRESS", ""),
            id="rerun-in-progress",
        ),
        pytest.param(
            _pipeline("{p-1}", created_on=_CREATED, state=_RUNNING),
            _pipeline("{p-1}", created_on=_CREATED, state=_FAILED, completed_on="2026-06-21T11:00:00.000000000Z"),
            (1, "COMPLETED", "FAILED"),
            id="late-completion",
        ),
    ],
)
def test_a_pipeline_that_changes_after_a_newer_one_was_synced_reaches_bronze_on_the_next_visit(
    http_mocker: HttpMocker, synced: dict[str, Any], changed: dict[str, Any], expected: tuple[int, str, str]
) -> None:
    """A rerun and a finished run keep the pipeline's uuid and created_on, so a
    cursor on created_on drops the new state once a newer pipeline is synced. The
    next visit to the repository carries the change to bronze, and it still stops
    at the first page whose oldest pipeline is unchanged."""
    config = BitbucketCloudConfigBuilder().build()
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(HttpRequest(_PIPELINES_URL, query_params=ANY_QUERY_PARAMS), _values_page(_NEWER, synced, _OLDER))

    first = read_stream(_CONNECTOR, "pipelines", config, sync_mode=SyncMode.incremental)

    assert not first.errors
    assert "{p-1}" in _emitted(first)

    resume_mocker = HttpMocker()
    with resume_mocker:
        resume_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
        resume_mocker.get(
            HttpRequest(_PIPELINES_URL, query_params=ANY_QUERY_PARAMS),
            [
                _next_page(_NEWER, changed, _OLDER, page=2),
                _values_page(
                    _pipeline(
                        "{p-oldest}",
                        created_on="2026-06-02T10:00:00.000000000Z",
                        state=_SUCCESSFUL,
                        completed_on="2026-06-02T10:05:00.000000000Z",
                    )
                ),
            ],
        )

        second = read_stream(
            _CONNECTOR,
            "pipelines",
            config,
            state=[m.state for m in first.state_messages][-1:],
            sync_mode=SyncMode.incremental,
        )
        pages = _listing_requests(resume_mocker, _PIPELINES_URL)

    assert not second.errors
    row = _emitted(second).get("{p-1}")
    assert row is not None, "the changed pipeline must reach bronze again"
    assert (row["run_number"], row["state_name"], row["result_name"]) == expected
    assert len(pages) == 1, f"the visit must stop at the page whose oldest pipeline is unchanged: {pages}"


@freezegun.freeze_time(_FROZEN)
def test_state_saved_on_created_on_rereads_pipelines_from_the_start_date() -> None:
    """State written while the cursor was created_on names no change stamp, so
    the first sync after the cursor moved reads each repository back to the start
    date and no further: a pipeline created before the saved cursor reaches bronze
    again, one created before the start date does not, and the state the sync
    leaves is keyed on the change stamp."""
    config = BitbucketCloudConfigBuilder().build()
    saved_cursor = {"created_on": "2026-06-20T10:00:00Z"}
    saved = AirbyteStateMessage(
        type=AirbyteStateType.STREAM,
        stream=AirbyteStreamState(
            stream_descriptor=StreamDescriptor(name="pipelines"),
            stream_state=AirbyteStateBlob(
                {
                    "use_global_cursor": False,
                    "states": [
                        {
                            "partition": {"parent_slice": {"workspace": "acme"}, "repo_full_name": "acme/app"},
                            "cursor": saved_cursor,
                        }
                    ],
                    "state": saved_cursor,
                    "lookback_window": 0,
                    "parent_state": {
                        "repositories": {
                            "use_global_cursor": False,
                            "states": [
                                {"partition": {"workspace": "acme"}, "cursor": {"updated_on": "2026-06-20T10:00:00Z"}}
                            ],
                            "state": {"updated_on": "2026-06-20T10:00:00Z"},
                            "lookback_window": 0,
                        }
                    },
                }
            ),
        ),
    )
    # WORKAROUND: the http_mocker fixture fails a test that leaves a mocked page unread, and this one must.
    walk_mocker = HttpMocker()
    with walk_mocker:
        walk_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
        walk_mocker.get(
            HttpRequest(_PIPELINES_URL, query_params=ANY_QUERY_PARAMS),
            [
                _next_page(
                    _pipeline(
                        "{p-1}",
                        created_on="2026-06-10T10:00:00.000000000Z",
                        state=_FAILED,
                        completed_on="2026-06-10T10:05:00.000000000Z",
                    ),
                    page=2,
                ),
                _next_page(
                    _pipeline(
                        "{p-before-start}",
                        created_on="2026-05-20T10:00:00.000000000Z",
                        state=_SUCCESSFUL,
                        completed_on="2026-05-20T10:05:00.000000000Z",
                    ),
                    page=3,
                ),
                _values_page(
                    _pipeline(
                        "{p-long-before-start}",
                        created_on="2026-04-20T10:00:00.000000000Z",
                        state=_SUCCESSFUL,
                        completed_on="2026-04-20T10:05:00.000000000Z",
                    )
                ),
            ],
        )

        output = read_stream(_CONNECTOR, "pipelines", config, state=[saved], sync_mode=SyncMode.incremental)
        pages = _listing_requests(walk_mocker, _PIPELINES_URL)

    assert not output.errors, output.errors
    assert list(_emitted(output)) == ["{p-1}"]
    assert len(pages) == 2, f"the walk must stop at the start date: {pages}"
    left = output.state_messages[-1].state.stream.stream_state.__dict__
    assert "changed_on" in left["state"], f"the new state must be keyed on the change stamp: {left}"


_PR_LISTING_URL = f"{BB_URL}/repositories/acme/app/pullrequests"


def _listing_urls(mocker: HttpMocker, url_prefix: str) -> list[str]:
    return [str(r.url) for r in mocker._mocker.request_history if str(r.url).startswith(url_prefix + "?")]


@freezegun.freeze_time(_FROZEN)
def test_the_listing_chain_is_read_once_for_every_stream_on_it(http_mocker: HttpMocker) -> None:
    """repositories, pull_requests and the children take their parents by reference,
    so the CDK's response cache answers every later stream from the first read: one
    sync over four streams, one request to the repository listing and one to the
    pull-request listing. Each child still emits its own copy of the parent cursor."""
    config = BitbucketCloudConfigBuilder().build()
    updated = "2026-06-20T10:00:00.000000+00:00"
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(HttpRequest(_PR_LISTING_URL, query_params=ANY_QUERY_PARAMS), _pr_listing(31, updated))
    http_mocker.get(
        HttpRequest(f"{_PR_LISTING_URL}/31/diffstat", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps({"values": [{"status": "modified", "new": {"path": "a.txt"}, "lines_added": 3}]}),
            status_code=200,
        ),
    )
    http_mocker.get(
        HttpRequest(f"{_PR_LISTING_URL}/31/commits", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps(
                {
                    "values": [
                        {
                            "hash": "b" * 40,
                            "date": "2026-06-19T10:00:00+00:00",
                            "message": "m",
                            "author": {"raw": "Ada <ada@example.com>", "user": {"account_id": "acc-42"}},
                            "parents": [],
                        }
                    ]
                }
            ),
            status_code=200,
        ),
    )

    output = read_streams(
        _CONNECTOR, ["repositories", "pull_requests", "pull_request_diffstat", "pull_request_commits"], config
    )

    assert not output.errors, output.errors
    by_stream = {}
    for r in output.records:
        by_stream.setdefault(r.record.stream, []).append(r.record.data)
    assert set(by_stream) == {"repositories", "pull_requests", "pull_request_diffstat", "pull_request_commits"}
    assert len(_listing_urls(http_mocker, _PR_LISTING_URL)) == 1, (
        f"pull_requests and two children, one listing read: {_listing_urls(http_mocker, _PR_LISTING_URL)}"
    )
    assert len(_listing_urls(http_mocker, _REPOS_URL)) == 1, (
        f"four streams, one repository read: {_listing_urls(http_mocker, _REPOS_URL)}"
    )
    states = {
        m.state.stream.stream_descriptor.name: m.state.stream.stream_state.__dict__ for m in output.state_messages
    }
    for child in ("pull_request_diffstat", "pull_request_commits"):
        parent = states[child]["parent_state"]["pull_requests"]["state"]["updated_on"]
        assert _instant(parent) == _instant(updated), (
            f"{child} must carry its own copy of the parent cursor: {states[child]}"
        )


@freezegun.freeze_time(_FROZEN)
def test_children_with_diverging_parent_cursors_each_read_the_listing(http_mocker: HttpMocker) -> None:
    """Sharing is an optimisation, never a coupling: when two children resume from
    different parent cursors their listing URLs differ, so each reads the vendor
    and neither sees the other's window."""
    config = BitbucketCloudConfigBuilder().build()
    config["bitbucket_start_date"] = "2026-01-01"
    updated = "2026-06-20T10:00:00.000000+00:00"
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(HttpRequest(_PR_LISTING_URL, query_params=ANY_QUERY_PARAMS), _pr_listing(31, updated))
    http_mocker.get(
        HttpRequest(f"{_PR_LISTING_URL}/31/diffstat", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps({"values": [{"status": "modified", "new": {"path": "a.txt"}, "lines_added": 3}]}),
            status_code=200,
        ),
    )
    http_mocker.get(
        HttpRequest(f"{_PR_LISTING_URL}/31/comments", query_params=ANY_QUERY_PARAMS),
        HttpResponse(body=json.dumps({"values": []}), status_code=200),
    )

    def child_state(stream: str, parent_cursor: str):
        return AirbyteStateMessage(
            type=AirbyteStateType.STREAM,
            stream=AirbyteStreamState(
                stream_descriptor=StreamDescriptor(name=stream),
                stream_state=AirbyteStateBlob(
                    {
                        "use_global_cursor": True,
                        "state": {
                            "pr_updated_on" if stream == "pull_request_diffstat" else "updated_on": parent_cursor
                        },
                        "lookback_window": 86400,
                        "parent_state": {
                            "pull_requests": {
                                "state": {"updated_on": parent_cursor},
                                "use_global_cursor": True,
                                "lookback_window": 86400,
                                "parent_state": {},
                            }
                        },
                    }
                ),
            ),
        )

    state = [
        child_state("pull_request_diffstat", "2026-06-10T00:00:00Z"),
        child_state("pull_request_comments", "2026-06-15T00:00:00Z"),
    ]

    output = read_streams(_CONNECTOR, ["pull_request_diffstat", "pull_request_comments"], config, state=state)

    assert not output.errors, output.errors
    asked = sorted(unquote_plus(u) for u in _listing_urls(http_mocker, _PR_LISTING_URL))
    assert len(asked) == 2 and asked[0] != asked[1], f"two windows, two reads: {asked}"
    assert 'updated_on >= "2026-06-0' in asked[0] and 'updated_on >= "2026-06-1' in asked[1], asked


@freezegun.freeze_time(_FROZEN)
def test_state_saved_under_a_previous_listing_name_restarts_that_child_at_the_floor(http_mocker: HttpMocker) -> None:
    """The listing's cursor lives in the child's state under the listing's name. A
    child resuming with state written under another name finds no parent cursor
    and lists from the start date again — the whole window, every repository.
    Renaming the listing therefore needs the saved key renamed with it; this pins
    what happens when it is not."""
    config = BitbucketCloudConfigBuilder().build()
    config["bitbucket_start_date"] = "2026-01-01"
    http_mocker.get(HttpRequest(_REPOS_URL, query_params=ANY_QUERY_PARAMS), _repos_page())
    http_mocker.get(
        HttpRequest(_PR_LISTING_URL, query_params=ANY_QUERY_PARAMS), _pr_listing(31, "2026-06-20T10:00:00.000000+00:00")
    )
    http_mocker.get(
        HttpRequest(f"{_PR_LISTING_URL}/31/diffstat", query_params=ANY_QUERY_PARAMS),
        HttpResponse(
            body=json.dumps({"values": [{"status": "modified", "new": {"path": "a.txt"}, "lines_added": 3}]}),
            status_code=200,
        ),
    )
    stale = AirbyteStateMessage(
        type=AirbyteStateType.STREAM,
        stream=AirbyteStreamState(
            stream_descriptor=StreamDescriptor(name="pull_request_diffstat"),
            stream_state=AirbyteStateBlob(
                {
                    "use_global_cursor": True,
                    "state": {"pr_updated_on": "2026-06-15T00:00:00Z"},
                    "lookback_window": 86400,
                    "parent_state": {
                        "pull_requests_for_diffstat": {
                            "state": {"updated_on": "2026-06-15T00:00:00Z"},
                            "use_global_cursor": True,
                            "parent_state": {},
                        }
                    },
                }
            ),
        ),
    )

    output = read_stream(_CONNECTOR, "pull_request_diffstat", config, state=[stale])

    assert not output.errors, output.errors
    asked = [unquote_plus(u) for u in _listing_urls(http_mocker, _PR_LISTING_URL)]
    assert asked and 'updated_on >= "2026-01-01' in asked[0], f"no cursor under the current name, so the floor: {asked}"
