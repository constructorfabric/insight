"""A workspace full of tags never makes reconcile loop, and reconcile deletes the tags it no longer uses.

An Airbyte workspace holds at most 100 tags and refuses the next create. Each
changed definition and each changed credential needs a new tag, so reconcile
deletes its own tags that no connection carries. A tag that reconcile cannot
write fails the pass. That pass starts no sync, because the next pass repeats
it. Only the pass that publishes a definition syncs without the tag: no later
pass publishes that definition again. A busy lock of the tags is no failure: the
pass ends without a result, and the next pass writes the tag.

Airbyte is a file that holds the tags and the connections of one workspace.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path

import pytest
from reconcile_inputs import PROVISION_ONLY, sync_user
from schedule_lock import MAX_LOCK_TIMEOUT_SECS
from test_shared_object_locks import FAKE_LEASE

ROOT = Path(__file__).resolve().parents[1]
CONNECTOR_DIR = ROOT.parent / "connectors" / "collaboration" / "zoom"
TENANT = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f"
DESTINATION = "dest-1"
TAG_LIMIT = 100
LIMIT_REASON = "The workspace has no free tag"

CFG_HASH = f"cfg-hash:{hashlib.sha256(b'{}').hexdigest()[:12]}"
OLD_CFG_HASH = "cfg-hash:000000000000"
CATALOG = f"catalog:{hashlib.sha256(b'nocode|1.0.0').hexdigest()[:12]}"
OLD_CATALOG = "catalog:000000000000"

FAKE_AIRBYTE = f"""
import fcntl, json, sys

store, method, path, body, limit = sys.argv[1:6]
request = json.loads(body or "{{}}")
with open(store, "r+") as file:
    fcntl.flock(file, fcntl.LOCK_EX)
    state = json.load(file)
    tags, connections = state["tags"], {{c["connectionId"]: c for c in state["connections"]}}
    state["calls"].append({{"path": path, "limit": limit}})
    answer, status = {{}}, 0

    if path.endswith("/workspaces/list_by_organization_id"):
        answer = {{"workspaces": [{{"workspaceId": "ws-1"}}]}}
    elif path == "/api/v1/tags/list":
        answer = tags
    elif path == "/api/v1/tags/create" and len(tags) >= {TAG_LIMIT}:
        answer, status = {{"message": "The workspace has reached the maximum number of tags."}}, 22
    elif path == "/api/v1/tags/create":
        state["created"] += 1
        answer = {{**request, "tagId": f"new-{{state['created']}}"}}
        tags.append(answer)
    elif path == "/api/v1/tags/delete":
        tags[:] = [tag for tag in tags if tag["tagId"] != request["tagId"]]
        for connection in connections.values():
            connection["tags"] = [tag for tag in connection["tags"] if tag["tagId"] != request["tagId"]]
    elif path == "/api/v1/connections/list":
        answer = {{"connections": state["connections"]}}
    elif path == "/api/v1/connections/create":
        answer = {{**request, "connectionId": "conn-1"}}
        state["connections"].append(answer)
    elif path == "/api/v1/connections/get":
        answer = connections[request["connectionId"]]
    elif method == "PATCH" and all(tag in tags for tag in request["tags"]):
        connections[path.rsplit("/", 1)[1]]["tags"] = request["tags"]
    else:
        answer, status = {{"message": "refused"}}, 22

    file.seek(0)
    file.truncate()
    json.dump(state, file)
print(json.dumps(answer))
sys.exit(status)
"""

AIRBYTE = """
ab__curl() { python3 "$FAKE_AIRBYTE" "$STORE" "$1" "$2" "${3:-}" "${6:-}"; }
"""

STUBS = (
    AIRBYTE
    + """
kubectl() { printf '{"metadata": {"resourceVersion": "1"}, "data": {}}'; }
valsec_check_secret()    { return 0; }
reconcile_definitions()  { printf 'noop\\tnone\\tdef-1\\n'; }
ab_source_definition_spec() { printf '{}'; }
reconcile_sources()      { printf 'noop\\tsrc-1\\n'; }
ab_update_source()       { :; }
ab_discover_schema()     { printf '{"catalogId": "catalog-1", "catalog": {"streams": []}}'; }
reconcile_resolve_destination_id() { printf 'dest-1'; }
reconcile_resolve_schedule() { printf 'annotation\\n0 5 * * *'; }
reconcile_refresh_catalog() { :; }
argo_apply_cronworkflow() { :; }
_reconcile_lock() { _RECONCILE_LOCK_SESSION=example; }
argo_submit_sync_trigger() { printf 'SYNC_TRIGGER %s\\n' "$6" >> "$CALLS"; }
"""
    + PROVISION_ONLY
)

RECREATE = f"""
ab_delete_source() {{ :; }}
ab_create_source() {{ printf '{{"sourceId": "src-2"}}'; }}
recreate() {{ reconcile_recreate_with_state "" src-1 def-1 example '{{}}' {"a" * 64} zoom bronze_zoom; }}
"""


def tag(name: str) -> dict[str, str]:
    return {"tagId": f"id-{name}", "workspaceId": "ws-1", "name": name, "color": "888888"}


def seed(tmp_path: Path, tags: list[str], carried: dict[str, list[str]]) -> None:
    """A workspace with <tags>, and connection `conn-<n>` of source `src-<n>` for each key of <carried>."""
    connections = [
        {
            "connectionId": f"conn-{number}",
            "sourceId": f"src-{number}",
            "destinationId": DESTINATION,
            "name": f"zoom-main-{TENANT}-conn",
            "tags": [tag(name) for name in names],
        }
        for number, names in carried.items()
    ]
    state = {"created": 0, "calls": [], "tags": [tag(name) for name in tags], "connections": connections}
    (tmp_path / "airbyte.json").write_text(json.dumps(state), encoding="utf-8")


def workspace_tags(tmp_path: Path) -> dict[str, str]:
    """The id of each tag of the workspace, by name."""
    state = json.loads((tmp_path / "airbyte.json").read_text(encoding="utf-8"))
    return {tag["name"]: tag["tagId"] for tag in state["tags"]}


def connection_tags(tmp_path: Path, number: str) -> set[str]:
    state = json.loads((tmp_path / "airbyte.json").read_text(encoding="utf-8"))
    connection = next(each for each in state["connections"] if each["connectionId"] == f"conn-{number}")
    return {tag["name"] for tag in connection["tags"]}


def bash(tmp_path: Path, body: str) -> subprocess.CompletedProcess[str]:
    (tmp_path / "fake_airbyte.py").write_text(FAKE_AIRBYTE, encoding="utf-8")
    script = f"""
    set -uo pipefail
    export INSIGHT_NAMESPACE=insight INSIGHT_TENANT_ID={TENANT} CONNECTORS_DIR="{ROOT.parent / "connectors"}"
    export AIRBYTE_URL=http://127.0.0.1:1 FAKE_AIRBYTE="{tmp_path / "fake_airbyte.py"}"
    export STORE="{tmp_path / "airbyte.json"}" CALLS="{tmp_path / "calls"}"
    source "{ROOT}/lib/reconcile.sh"
    {body}
    """
    env = {key: value for key, value in os.environ.items() if not key.startswith("CONNECTOR_SCHEDULES_DB_")}
    env["PATH"] = f"{Path(sys.executable).parent}{os.pathsep}{env['PATH']}"
    return subprocess.run(["bash", "-c", script], env=env, capture_output=True, text=True, check=False)


def tick(tmp_path: Path, overrides: str = "") -> tuple[subprocess.CompletedProcess[str], int]:
    """One pass over the instance of `src-1`, and the number of syncs that it started."""
    calls = tmp_path / "calls"
    calls.write_text("", encoding="utf-8")
    result = bash(
        tmp_path,
        f"""
        {STUBS}
        {overrides}
        {sync_user(tmp_path / "sync-user", DESTINATION)}
        ab_destination_credentials_init || exit 1
        _reconcile_one_connector zoom "{CONNECTOR_DIR}" 1.0.0 nocode "" "" \\
          bronze_zoom main insight-zoom-main 0 0 "" "" ws-1
        """,
    )
    return result, calls.read_text(encoding="utf-8").count("SYNC_TRIGGER")


@pytest.mark.parametrize(
    "carried",
    [["insight", CFG_HASH, OLD_CATALOG], ["insight", OLD_CFG_HASH, CATALOG]],
    ids=["changed-definition", "changed-credential"],
)
def test_a_tag_that_airbyte_refuses_starts_no_sync_in_any_pass(tmp_path: Path, carried: list[str]) -> None:
    foreign = [f"team-{index}" for index in range(TAG_LIMIT - len(carried))]
    seed(tmp_path, carried + foreign, {"1": carried})

    for attempt in ("first", "second"):
        result, syncs = tick(tmp_path)

        assert syncs == 0, f"the {attempt} pass started a sync"
        output = result.stdout + result.stderr
        assert result.returncode != 0, f"the {attempt} pass reports the failure: {output}"
        assert connection_tags(tmp_path, "1") == set(carried), f"the {attempt} pass changed the tags"
        assert output.count(LIMIT_REASON) == 1, f"the {attempt} pass names the limit once: {output}"
        assert "maximum number of tags" not in output, "the answer of Airbyte stays out of the log"


def test_a_tag_that_airbyte_refuses_for_another_reason_is_not_reported_as_the_limit(tmp_path: Path) -> None:
    carried = ["insight", CFG_HASH, OLD_CATALOG]
    seed(tmp_path, carried, {"1": carried})
    refused = """
    ab__curl() {
      [[ "$2" != /api/v1/tags/create ]] || { printf '{"message": "example refusal"}'; return 22; }
      python3 "$FAKE_AIRBYTE" "$STORE" "$1" "$2" "${3:-}" "${6:-}"
    }
    """

    result, syncs = tick(tmp_path, refused)

    assert (result.returncode, syncs) == (1, 0), result.stdout + result.stderr
    assert LIMIT_REASON not in result.stdout + result.stderr


@pytest.mark.parametrize(
    ("carried", "definition", "owed"),
    [
        (None, "noop\\tnone", []),
        (["insight", OLD_CFG_HASH, CATALOG], "noop\\tnone", []),
        (["insight", CFG_HASH, OLD_CATALOG], "noop\\tnone", []),
        (["insight", CFG_HASH, OLD_CATALOG], "republish\\tmajor", ["SYNC_TRIGGER major"]),
        (["insight", CFG_HASH, OLD_CATALOG], "republish\\tminor", ["SYNC_TRIGGER minor"]),
    ],
    ids=["created", "changed-credential", "changed-catalog", "published-major", "published-minor"],
)
def test_a_busy_tag_lock_ends_the_pass_without_a_result(
    tmp_path: Path, carried: list[str] | None, definition: str, owed: list[str]
) -> None:
    seed(tmp_path, carried or [], {"1": carried} if carried else {})
    busy = """
    _reconcile_lock() { return 3; }
    _reconcile_end_instance() { cat >/dev/null; printf 'RESULT %s\\n' "$4" >> "$CALLS"; }
    trap 'printf "FAILED %s\\n" "${_RECONCILE_FAILED:-0}" >> "$CALLS"' EXIT
    """
    publishes = f"reconcile_definitions() {{ printf '{definition}\\tdef-1\\n'; }}"

    for overrides, calls in ((busy + publishes, owed), (busy, [])):
        result, _ = tick(tmp_path, overrides)

        assert result.returncode == 0, result.stdout + result.stderr
        assert (tmp_path / "calls").read_text(encoding="utf-8").splitlines() == [*calls, "FAILED 0"], result.stderr
        assert result.stderr.count("The lock of the Airbyte tags is busy.") == 1, result.stderr
        assert "ERROR" not in result.stderr, result.stderr
        assert connection_tags(tmp_path, "1") == set(carried or [])

    result, syncs = tick(tmp_path)
    assert (result.returncode, syncs) == (0, 1), result.stdout + result.stderr
    assert connection_tags(tmp_path, "1") == {"insight", CFG_HASH, CATALOG}


@pytest.mark.parametrize("full", [False, True], ids=["free-tag", "no-free-tag"])
def test_a_recreate_tags_the_connection_and_survives_a_refused_tag(tmp_path: Path, full: bool) -> None:
    seed(tmp_path, [f"team-{index}" for index in range(TAG_LIMIT)] if full else [], {})

    result = bash(
        tmp_path,
        f"""
        {STUBS}
        {RECREATE}
        recreate
        """,
    )

    assert result.returncode == 0, result.stdout + result.stderr
    assert result.stdout.splitlines()[-1] == "src-2\tconn-1"
    assert connection_tags(tmp_path, "1") == (set() if full else {"insight", "cfg-hash:aaaaaaaaaaaa"})
    assert ("Tag write on connection conn-1 failed." in result.stderr) == full, result.stderr


def test_a_recreate_with_a_busy_tag_lock_reports_no_failed_write(tmp_path: Path) -> None:
    seed(tmp_path, [], {})

    result = bash(
        tmp_path,
        f"""
        {STUBS}
        {RECREATE}
        _reconcile_lock() {{ return 3; }}
        recreate
        """,
    )

    assert result.returncode == 0, result.stdout + result.stderr
    assert result.stdout.splitlines()[-1] == "src-2\tconn-1"
    assert result.stderr.count("The lock of the Airbyte tags is busy.") == 1, result.stderr
    assert "WARN" not in result.stderr, result.stderr


@pytest.mark.parametrize("bump_kind", ["major", "minor"])
def test_a_published_definition_syncs_once_while_airbyte_refuses_its_tag(tmp_path: Path, bump_kind: str) -> None:
    carried = ["insight", CFG_HASH, OLD_CATALOG]
    foreign = [f"team-{index}" for index in range(TAG_LIMIT - len(carried))]
    seed(tmp_path, carried + foreign, {"1": carried})
    publishes = f"reconcile_definitions() {{ printf 'republish\\t{bump_kind}\\tdef-1\\n'; }}"

    result, _ = tick(tmp_path, publishes)
    assert (tmp_path / "calls").read_text(encoding="utf-8") == f"SYNC_TRIGGER {bump_kind}\n", result.stdout
    assert result.returncode != 0, "the pass reports the refused tag"

    assert [tick(tmp_path)[1] for _ in range(2)] == [0, 0], "no later pass syncs without the tag"

    state = json.loads((tmp_path / "airbyte.json").read_text(encoding="utf-8"))
    state["tags"].pop()
    (tmp_path / "airbyte.json").write_text(json.dumps(state), encoding="utf-8")
    assert [tick(tmp_path)[1] for _ in range(2)] == [1, 0], "the pass that writes the tag syncs"


@pytest.mark.parametrize(
    "carried",
    [["insight", CFG_HASH, OLD_CATALOG], ["insight", OLD_CFG_HASH, CATALOG], ["insight", OLD_CFG_HASH, OLD_CATALOG]],
    ids=["changed-definition", "changed-credential", "both"],
)
def test_a_workspace_full_of_unused_tags_heals_in_one_pass(tmp_path: Path, carried: list[str]) -> None:
    in_use = ["insight", "cfg-hash:aaaaaaaaaaaa", "catalog:aaaaaaaaaaaa"]
    kept = {*in_use, "team-a", "catalog:beta", "cfg-hash:team-a"}
    prefixes = ["cfg-hash", "catalog"]
    unused = [f"{prefixes[index % 2]}:{index:012d}" for index in range(1, TAG_LIMIT + 1)]
    tags = [*carried, *sorted(kept - {"insight"}), *unused][:TAG_LIMIT]
    seed(tmp_path, tags, {"1": carried, "2": in_use})

    result, syncs = tick(tmp_path)

    assert (result.returncode, syncs) == (0, 1), result.stdout + result.stderr
    assert connection_tags(tmp_path, "1") == {"insight", CFG_HASH, CATALOG}
    assert connection_tags(tmp_path, "2") == set(in_use), "a tag in use survives"
    assert set(workspace_tags(tmp_path)) == {CFG_HASH, CATALOG, *kept}

    result, syncs = tick(tmp_path)
    assert (result.returncode, syncs) == (0, 0), result.stdout + result.stderr


def test_a_created_connection_syncs_once_and_only_with_its_tags(tmp_path: Path) -> None:
    foreign = [f"team-{index}" for index in range(TAG_LIMIT)]
    seed(tmp_path, foreign, {})
    result, syncs = tick(tmp_path)
    assert (result.returncode, syncs) == (1, 0), result.stdout + result.stderr

    state = json.loads((tmp_path / "airbyte.json").read_text(encoding="utf-8"))
    state["tags"] = state["tags"][:-3]
    (tmp_path / "airbyte.json").write_text(json.dumps(state), encoding="utf-8")

    assert [tick(tmp_path)[1] for _ in range(2)] == [1, 0], "one sync, in the pass that writes the tags"
    assert connection_tags(tmp_path, "1") == {"insight", CFG_HASH, CATALOG}
    assert len(state["connections"]) == 1


def test_the_insight_tag_survives_while_no_connection_carries_it(tmp_path: Path) -> None:
    seed(tmp_path, ["insight", "team-a", OLD_CATALOG], {"1": []})

    result, _ = tick(tmp_path)

    assert result.returncode == 0, result.stdout + result.stderr
    assert workspace_tags(tmp_path)["insight"] == "id-insight", "reconcile deleted the tag and made a new one"
    assert set(workspace_tags(tmp_path)) == {"insight", "team-a", CFG_HASH, CATALOG}


@pytest.mark.parametrize(
    "listing",
    ['{"message": "example refusal"}', '{"connections": [{"tags": [{"name": "insight"}]}]}', "example gateway page"],
    ids=["no-connections", "tag-without-id", "not-json"],
)
def test_an_unreadable_connection_listing_deletes_no_tag_and_fails_no_instance(tmp_path: Path, listing: str) -> None:
    carried = ["insight", CFG_HASH, OLD_CATALOG]
    seed(tmp_path, [*carried, "catalog:bbbbbbbbbbbb"], {"1": carried})
    unreadable = f"""
    ab_list_connections() {{ jq -c .connections "$STORE"; }}
    ab__curl() {{
      if [[ "$2" == /api/v1/connections/list ]]; then printf '%s' '{listing}'; return 0; fi
      python3 "$FAKE_AIRBYTE" "$STORE" "$1" "$2" "${{3:-}}" "${{6:-}}"
    }}
    """

    result, syncs = tick(tmp_path, unreadable)

    assert (result.returncode, syncs) == (0, 1), result.stdout + result.stderr
    assert set(workspace_tags(tmp_path)) == {*carried, "catalog:bbbbbbbbbbbb", CATALOG}
    assert '"level":"warn"' in result.stdout, result.stdout


def refuses_to_delete(*names: str) -> str:
    """An Airbyte that refuses the delete of each tag of <names>."""
    refused = " ".join(f"id-{name}" for name in names)
    return f"""
    ab__curl() {{
      if [[ "$2" == /api/v1/tags/delete && " {refused} " == *" $(jq -r .tagId <<<"$3") "* ]]; then return 22; fi
      python3 "$FAKE_AIRBYTE" "$STORE" "$1" "$2" "${{3:-}}" "${{6:-}}"
    }}
    """


def cleanup_warnings(stderr: str) -> list[tuple[int, int]]:
    """The refused and the skipped deletes in each warning of a cleanup."""
    entries = [json.loads(line) for line in stderr.splitlines() if line.startswith("{")]
    return [(entry["refused_deletes"], entry["skipped_deletes"]) for entry in entries if entry["level"] == "warn"]


def test_a_tag_that_airbyte_does_not_delete_keeps_no_other_unused_tag(tmp_path: Path) -> None:
    carried = ["insight", CFG_HASH, OLD_CATALOG]
    seed(tmp_path, [*carried, "catalog:aaaaaaaaaaaa", "catalog:bbbbbbbbbbbb", "catalog:cccccccccccc"], {"1": carried})

    result, syncs = tick(tmp_path, refuses_to_delete("catalog:bbbbbbbbbbbb"))

    assert (result.returncode, syncs) == (0, 1), result.stdout + result.stderr
    assert set(workspace_tags(tmp_path)) == {"insight", CFG_HASH, CATALOG, "catalog:bbbbbbbbbbbb"}
    assert cleanup_warnings(result.stderr) == [(1, 0), (1, 0)], "one warning for each of the two cleanups"


def test_a_full_workspace_that_keeps_its_unused_tags_is_not_reported_as_one_without_them(tmp_path: Path) -> None:
    carried = ["insight", CFG_HASH, OLD_CATALOG]
    unused = [f"catalog:{index:012d}" for index in range(1, TAG_LIMIT - len(carried) + 1)]
    seed(tmp_path, carried + unused, {"1": carried})

    result, syncs = tick(tmp_path, refuses_to_delete(*unused))

    output = result.stdout + result.stderr
    assert (result.returncode, syncs) == (1, 0), output
    assert output.count(LIMIT_REASON) == 1, output
    assert "no tag that it can delete" not in output, output
    assert cleanup_warnings(result.stderr) == [(len(unused), 0)], "one warning for all refused deletes"


def test_each_cleanup_stops_at_its_time_limit_and_the_tag_is_written(tmp_path: Path) -> None:
    carried = ["insight", CFG_HASH, OLD_CATALOG]
    unused = [f"catalog:{index:012d}" for index in range(1, 7)]
    seed(tmp_path, [*carried, *unused], {"1": carried})
    slow = """
    eval "$(declare -f ab_delete_tag | sed '1s/^/real_/')"
    ab_delete_tag() { real_ab_delete_tag "$@"; SECONDS="${deadline}"; }
    """

    result, syncs = tick(tmp_path, slow)

    assert (result.returncode, syncs) == (0, 1), result.stdout + result.stderr
    assert connection_tags(tmp_path, "1") == {"insight", CFG_HASH, CATALOG}
    assert set(workspace_tags(tmp_path)) == {"insight", CFG_HASH, CATALOG, *unused[1:]}, "one delete in each cleanup"
    assert cleanup_warnings(result.stderr) == [(0, 5), (0, 5)], result.stderr


def test_a_delete_that_hangs_leaves_time_for_the_tags_after_it(tmp_path: Path) -> None:
    carried = ["insight", CFG_HASH, OLD_CATALOG]
    seed(tmp_path, [*carried, "catalog:aaaaaaaaaaaa", "catalog:bbbbbbbbbbbb", "catalog:cccccccccccc"], {"1": carried})
    hangs = """
    eval "$(declare -f ab_delete_tag | sed '1s/^/real_/')"
    ab_delete_tag() {
      if [[ "$2" == id-catalog:aaaaaaaaaaaa ]]; then SECONDS=$((SECONDS + $3)); return 28; fi
      real_ab_delete_tag "$@"
      if [[ "$2" == id-catalog:bbbbbbbbbbbb ]]; then SECONDS=$((deadline - RECONCILE_TAG_DELETE_TIMEOUT_SECS + 1)); fi
    }
    """

    result, syncs = tick(tmp_path, hangs)

    assert (result.returncode, syncs) == (0, 1), result.stdout + result.stderr
    assert set(workspace_tags(tmp_path)) == {"insight", CFG_HASH, CATALOG, "catalog:aaaaaaaaaaaa"}

    cap = int(bash(tmp_path, 'echo "$RECONCILE_TAG_DELETE_TIMEOUT_SECS"').stdout)
    calls = json.loads((tmp_path / "airbyte.json").read_text(encoding="utf-8"))["calls"]
    limits = [int(call["limit"]) for call in calls if call["path"] == "/api/v1/tags/delete"]
    assert len(limits) == 3, limits
    assert max(limits) <= cap, f"a delete takes at most {cap} s: {limits}"
    assert limits[1] < cap, f"the last delete of a cleanup takes at most the time that remains: {limits}"


def test_slow_listings_leave_the_deletes_their_time(tmp_path: Path) -> None:
    carried = ["insight", CFG_HASH, OLD_CATALOG]
    seed(tmp_path, [*carried, "catalog:aaaaaaaaaaaa"], {"1": carried})
    slow = """
    RECONCILE_TAG_CLEANUP_BUDGET_SECS=3
    eval "$(declare -f ab_unused_tag_ids | sed '1s/^/real_/')"
    ab_unused_tag_ids() { sleep 3; real_ab_unused_tag_ids "$@"; }
    """

    result, syncs = tick(tmp_path, slow)

    assert (result.returncode, syncs) == (0, 1), result.stdout + result.stderr
    assert set(workspace_tags(tmp_path)) == {"insight", CFG_HASH, CATALOG}


def test_both_cleanups_of_a_tag_write_take_less_than_the_lock_wait(tmp_path: Path) -> None:
    result = bash(tmp_path, 'echo "$RECONCILE_TAG_DELETE_TIMEOUT_SECS $RECONCILE_TAG_CLEANUP_BUDGET_SECS"')

    delete, cleanup = map(int, result.stdout.split())
    assert delete < cleanup, "a delete that hangs leaves time for the next one"
    assert 2 * cleanup < MAX_LOCK_TIMEOUT_SECS


def test_a_run_never_deletes_a_tag_that_another_run_is_about_to_attach(tmp_path: Path) -> None:
    carried = ["insight", OLD_CATALOG]
    seed(tmp_path, carried, {"1": carried, "2": carried})
    (tmp_path / "locks").mkdir()

    result = bash(
        tmp_path,
        f"""
        export LOCKS="{tmp_path / "locks"}"
        {AIRBYTE}
        {FAKE_LEASE}
        eval "$(declare -f ab_patch_connection_tags | sed '1s/^/real_/')"
        ab_patch_connection_tags() {{ [[ "$1" != conn-1 ]] || sleep 3; real_ab_patch_connection_tags "$@"; }}
        reconcile_record_catalog zoom conn-1 catalog:111111111111 & first=$!
        sleep 1.5
        reconcile_record_catalog zoom conn-2 catalog:222222222222 & second=$!
        wait "$first" && wait "$second"
        """,
    )

    assert result.returncode == 0, result.stdout + result.stderr
    assert connection_tags(tmp_path, "1") == {"insight", "catalog:111111111111"}
    assert connection_tags(tmp_path, "2") == {"insight", "catalog:222222222222"}
    assert set(workspace_tags(tmp_path)) == {"insight", "catalog:111111111111", "catalog:222222222222"}


def test_a_run_without_the_schedule_database_writes_its_tag_and_deletes_none(tmp_path: Path) -> None:
    carried = ["insight", OLD_CATALOG]
    seed(tmp_path, [*carried, "catalog:bbbbbbbbbbbb"], {"1": carried})

    result = bash(tmp_path, f"{AIRBYTE}\nreconcile_record_catalog zoom conn-1 {CATALOG}")

    assert result.returncode == 0, result.stdout + result.stderr
    assert connection_tags(tmp_path, "1") == {"insight", CATALOG}
    assert set(workspace_tags(tmp_path)) == {*carried, "catalog:bbbbbbbbbbbb", CATALOG}, "no lock guards a delete"


def test_each_call_under_the_tag_lock_has_a_time_limit(tmp_path: Path) -> None:
    carried = ["insight", OLD_CATALOG]
    seed(tmp_path, [*carried, "catalog:bbbbbbbbbbbb"], {"1": carried})

    result = bash(
        tmp_path,
        f"""
        {AIRBYTE}
        reconcile_with_object_lock() {{
          shift
          _RECONCILE_LOCK_SESSION=example
          jq -c '.calls = []' "$STORE" > "$STORE.next" && mv "$STORE.next" "$STORE"
          "$@"
        }}
        reconcile_record_catalog zoom conn-1 {CATALOG}
        """,
    )

    assert result.returncode == 0, result.stdout + result.stderr
    calls = json.loads((tmp_path / "airbyte.json").read_text(encoding="utf-8"))["calls"]
    assert {call["path"].split("/")[-1] for call in calls} == {"list", "create", "delete", "conn-1"}, calls
    assert [call for call in calls if not call["limit"]] == []


def test_each_call_for_the_token_has_a_time_limit(tmp_path: Path) -> None:
    secret = {"data": {f"instance-admin-client-{key}": "ZXhhbXBsZQ==" for key in ("id", "secret")}}
    (tmp_path / "bin").mkdir()
    for command, answer in {"curl": {"access_token": "example-token"}, "kubectl": secret}.items():
        fake = tmp_path / "bin" / command
        fake.write_text(
            f'#!/usr/bin/env bash\nprintf \'%s limit=%s %s\\n\' {command} "${{LIMIT:-}}" "$*" >> "$CALLS"\n'
            f"printf '%s' '{json.dumps(answer)}'\n",
            encoding="utf-8",
        )
        fake.chmod(0o755)

    result = bash(
        tmp_path,
        f"""
        export PATH="{tmp_path / "bin"}:$PATH" AIRBYTE_TOKEN_CACHE="{tmp_path / "token"}"
        unset AIRBYTE_TOKEN
        timeout() {{ LIMIT="$1" command timeout "$@"; }}
        ab_get_token
        """,
    )

    assert result.stdout == "example-token", result.stderr
    kubectl, curl = (tmp_path / "calls").read_text(encoding="utf-8").splitlines()
    assert kubectl.startswith("kubectl limit=60 "), kubectl
    assert "--max-time 60" in curl, curl
