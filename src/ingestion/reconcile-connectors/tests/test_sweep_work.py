"""Which connector instances a tick calls configured.

The sweep's snapshot is what the page prints as "these are your connectors", and
the read surface treats a sealed snapshot as authoritative. So the set is worth
a test of its own: too wide and the page lists connectors the install does not
have, too narrow and a configured one reads as removed.

Drives the real bash rather than a transcription of it — what the plan's shape
does to the snapshot is the whole point, and a rewrite in Python would test the
rewrite.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import io
import json
import shlex
import subprocess
import sys
import urllib.request
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "python"))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))

from sweep.__main__ import run

ROOT = Path(__file__).resolve().parents[1]

CONNECTIONS = json.dumps(
    [
        {"name": "alpha-main-default-conn", "connectionId": "conn-alpha"},
        {"name": "bravo-main-default-conn", "connectionId": "conn-bravo"},
        {"name": "alpha-second-default-conn", "connectionId": "conn-alpha-second"},
        {"name": "alpha-main-neighbour-conn", "connectionId": "conn-alpha-neighbour"},
    ]
)


def plan_row(
    name: str, source_id: str = "main", secret: str = "insight-secret", tenant: str = "default", cfg_hash: str = "hash"
) -> str:
    """One `disc_load_instances` row.

    Eleven columns: the descriptor's seven, the instance's three, the tenant.
    Written with escapes because the stub renders it through `printf '%b'` — a
    literal tab here would be indistinguishable from the padding around it.
    """
    namespace = "bronze_" + name.replace("-", "_")
    return "\\t".join([name, "dir", "1", "nocode", "", "", namespace, source_id, secret, cfg_hash, tenant])


#: One instance each of two connectors, and a third the install does not
#: configure — the plan carries it with its instance columns empty.
DEFAULT_PLAN = "\\n".join([plan_row("alpha"), plan_row("bravo"), plan_row("charlie", source_id="", secret="")])


def secret(connector: str, tenant: str) -> dict[str, object]:
    return {
        "metadata": {
            "name": f"{connector}-{tenant}",
            "labels": {"insight.cyberfabric.com/tenant": tenant},
            "annotations": {
                "insight.cyberfabric.com/connector": connector,
                "insight.cyberfabric.com/source-id": "main",
            },
        },
        "data": {"token": "ZXhhbXBsZQ=="},
    }


def instance_labels(source_id: str, connector: str = "example", tenant: str = "default") -> dict[str, str]:
    return {
        "insight.cyberfabric.com/tenant": tenant,
        "insight.cyberfabric.com/connector": connector,
        "insight.cyberfabric.com/source-id": source_id,
    }


def build_work(
    plan: str = DEFAULT_PLAN,
    *,
    unreadable: bool = False,
    cronworkflows: str = '{"items":[]}',
    list_failed: bool = False,
) -> subprocess.CompletedProcess[str]:
    """Call `sweep__build_work` with its collaborators replaced.

    The plan is the one thing each case varies. Everything else is stubbed to a
    fixed answer so a failure can only be the function under test.
    """
    loader = "return 1" if unreadable else f"printf '%b\\n' {json.dumps(plan)}"
    list_crons = "return 1" if list_failed else f"printf '%s' {shlex.quote(cronworkflows)}"
    script = f"""
    set -uo pipefail
    export INSIGHT_NAMESPACE=example-namespace
    source "{ROOT}/lib/sweep.sh"
    kubectl() {{ printf 'kubectl-arg:%s\\n' "$@" >&2; {list_crons}; }}
    source "{ROOT}/lib/log.sh"
    disc_load_instances() {{ {loader}; }}
    reconcile_compute_connection_name() {{ printf '%s-%s-%s-conn' "$1" "$2" "$INSIGHT_TENANT_ID"; }}
    sweep__build_work "tick-1" {json.dumps(CONNECTIONS)}
    """
    return subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)


@pytest.fixture
def ledger_rows(monkeypatch: pytest.MonkeyPatch) -> list[dict[str, object]]:
    rows: list[dict[str, object]] = []

    def urlopen(request: urllib.request.Request, timeout: int) -> io.BytesIO:
        query = parse_qs(urlsplit(request.full_url).query).get("query", [""])[0]
        if query.startswith("INSERT INTO ingestion_history.sync_events "):
            assert request.data is not None
            rows.extend(json.loads(line) for line in request.data.decode().splitlines())
        return io.BytesIO(b'{"data":[]}' if request.get_method() == "GET" else b"")

    monkeypatch.setattr(urllib.request, "urlopen", urlopen)
    for key, value in {
        "AIRBYTE_URL": "http://example.test",
        "AIRBYTE_TOKEN": "example-token",
        "RECONCILE_DEST_CLICKHOUSE_HOST": "example.test",
        "RECONCILE_DEST_CLICKHOUSE_PORT": "8123",
        "RECONCILE_SWEEP_CLICKHOUSE_USERNAME": "example-user",
        "RECONCILE_SWEEP_CLICKHOUSE_PASSWORD": "example-password",
        "RECONCILE_DEST_CLICKHOUSE_PROTOCOL": "http",
        "RECONCILE_DEST_CLICKHOUSE_CLUSTER_MODE": "false",
    }.items():
        monkeypatch.setenv(key, value)
    return rows


@pytest.mark.parametrize("scenario", ["applied", "missing", "list-failed", "list-unreadable"])
def test_applied_schedules_are_recorded_and_lookup_failures_still_seal_the_tick(
    scenario: str, ledger_rows: list[dict[str, object]]
) -> None:
    schedules = ["0 5 * * *", "0 17 * * *"]
    crons = {
        "items": [
            {
                "metadata": {
                    "name": "example-main-default-sync",
                    "labels": instance_labels("example-main"),
                    "annotations": {"insight.cyberfabric.com/schedule-origin": "annotation"},
                },
                "spec": {"schedules": schedules, "timezone": "Europe/London", "suspend": True},
            },
            {
                "metadata": {"name": "example-second-default-sync", "labels": instance_labels("example-second")},
                "spec": {"schedules": ["0 8 * * *"], "suspend": False},
            },
        ]
    }
    listed = json.dumps(crons) if scenario == "applied" else '{"items":[]}'
    if scenario == "list-unreadable":
        listed = "not JSON"
    result = build_work(
        "\\n".join([plan_row("example", "example-main"), plan_row("example", "example-second")]),
        cronworkflows=listed,
        list_failed=scenario == "list-failed",
    )

    assert result.returncode == 0, result.stderr
    work = json.loads(result.stdout)
    assert [(c["name"], c["source_id"]) for c in work["connectors"]] == [
        ("example", "example-main"),
        ("example", "example-second"),
    ]
    assert result.stderr.count("kubectl-arg:cronworkflows.argoproj.io\n") == 1
    if scenario != "applied":
        assert '"level":"warn"' in result.stderr
        for connector in work["connectors"]:
            assert connector["schedules"] == []
            assert connector["schedule_timezone"] == ""
            assert connector["schedule_origin"] == ""
            assert connector["schedule_suspended"] is False

    rows = ledger_rows
    assert run(io.StringIO(result.stdout)) == 0
    assert [row["event"] for row in rows] == ["connector.configured", "connector.configured", "sweep.completed"]
    assert rows[0]["schedules"] == (schedules if scenario == "applied" else [])
    assert rows[0]["schedule_timezone"] == ("Europe/London" if scenario == "applied" else "")
    assert rows[0]["schedule_origin"] == ("annotation" if scenario == "applied" else "")
    assert rows[0]["schedule_suspended"] is (scenario == "applied")
    assert rows[1]["schedules"] == (["0 8 * * *"] if scenario == "applied" else [])
    assert rows[1]["schedule_timezone"] == ""
    assert rows[1]["schedule_origin"] == ""
    assert rows[1]["schedule_suspended"] is False
    assert "schedules" not in rows[2]


def test_the_sweep_lists_only_connector_cronworkflows_in_its_namespace() -> None:
    result = build_work()

    assert result.returncode == 0, result.stderr
    arguments = [
        line.removeprefix("kubectl-arg:") for line in result.stderr.splitlines() if line.startswith("kubectl-arg:")
    ]
    assert arguments == [
        "-n",
        "example-namespace",
        "get",
        "cronworkflows.argoproj.io",
        "-l",
        "app.kubernetes.io/component=connector-sync",
        "-o",
        "json",
    ]


@pytest.mark.parametrize("malformed", [{"schedules": "0 5 * * *"}, {"suspend": "false"}])
def test_a_malformed_cronworkflow_loses_only_its_own_schedule(
    malformed: dict[str, object], ledger_rows: list[dict[str, object]]
) -> None:
    crons = {
        "items": [
            {
                "metadata": {
                    "name": f"example-{source}-default-sync",
                    "labels": instance_labels(source),
                    "annotations": {"insight.cyberfabric.com/schedule-origin": "annotation"},
                },
                "spec": {
                    "schedules": ["0 5 * * *"],
                    "timezone": "UTC",
                    "suspend": True,
                    **(malformed if source == "main" else {}),
                },
            }
            for source in ["main", "second"]
        ]
    }
    result = build_work(
        "\\n".join([plan_row("example", "main"), plan_row("example", "second")]), cronworkflows=json.dumps(crons)
    )

    assert result.returncode == 0, result.stderr
    assert run(io.StringIO(result.stdout)) == 0
    assert [row["event"] for row in ledger_rows] == ["connector.configured", "connector.configured", "sweep.completed"]
    assert [row["source_id"] for row in ledger_rows[:2]] == ["main", "second"]
    expected = [
        {"schedules": [], "schedule_timezone": "", "schedule_origin": "", "schedule_suspended": False},
        {
            "schedules": ["0 5 * * *"],
            "schedule_timezone": "UTC",
            "schedule_origin": "annotation",
            "schedule_suspended": True,
        },
    ]
    for row, fields in zip(ledger_rows, expected, strict=False):
        assert {key: row[key] for key in fields} == fields, f"should isolate: {malformed!r}"


@pytest.mark.parametrize(
    "malformed",
    [{"schedules": "0 5 * * *"}, {"schedules": ["0 5 * * *", 7]}, {"schedule_timezone": 7}, {"schedule_origin": 7}],
)
def test_each_bad_schedule_shape_keeps_the_instance_configured_and_seals(
    malformed: dict[str, object], ledger_rows: list[dict[str, object]]
) -> None:
    work = {
        "tick_id": "example-tick",
        "connectors": [
            {
                "name": "example",
                "tenant_id": "example-tenant",
                "source_id": "main",
                "schedules": ["0 5 * * *"],
                "schedule_timezone": "UTC",
                "schedule_origin": "annotation",
                "schedule_suspended": True,
                **malformed,
            }
        ],
    }

    assert run(io.StringIO(json.dumps(work))) == 0
    assert [row["event"] for row in ledger_rows] == ["connector.configured", "sweep.completed"]
    configured = ledger_rows[0]
    assert (configured["connector"], configured["insight_tenant_id"], configured["source_id"]) == (
        "example",
        "example-tenant",
        "main",
    )
    assert configured["schedules"] == [], f"should reject: {malformed!r}"
    assert configured["schedule_timezone"] == ""
    assert configured["schedule_origin"] == ""
    assert configured["schedule_suspended"] is False
    assert ledger_rows[1]["tick_id"] == "example-tick"


def names(result: subprocess.CompletedProcess) -> list[str]:
    work = json.loads(result.stdout)
    return [c["name"] for c in work["connectors"]]


class TestConfiguredMeansTheInstallHasIt:
    def test_a_descriptor_without_a_secret_is_not_configured(self) -> None:
        """Descriptors are every connector the product ships. Reporting them all
        fills the page with connectors this install never had — and reconcile
        agrees: without a Secret it deletes the source rather than driving it."""
        result = build_work()

        assert result.returncode == 0, result.stderr
        assert names(result) == ["alpha", "bravo"]

    def test_a_connector_with_a_secret_is_configured_even_with_no_connection(self) -> None:
        """A configured connector that never ran is a state the page must be
        able to show, so it is reported without a connection id, not dropped."""
        result = build_work("\\n".join([plan_row("alpha"), plan_row("delta")]))

        assert result.returncode == 0, result.stderr
        work = json.loads(result.stdout)
        by_name = {c["name"]: c for c in work["connectors"]}
        assert by_name["alpha"]["connection_id"] == "conn-alpha"
        assert "connection_id" not in by_name["delta"]

    def test_an_unreadable_plan_records_nothing_at_all(self) -> None:
        """A failed read is not an empty install. Recording one would seal a
        snapshot saying every connector is no longer configured, which the read
        surface takes at face value — so no snapshot is built."""
        result = build_work(unreadable=True)

        assert result.returncode == 1
        logged = json.loads(result.stdout)
        assert logged["level"] == "warn"
        assert "tick_id" not in logged

    def test_a_secret_without_a_tenant_is_left_out_and_the_others_are_recorded(
        self, ledger_rows: list[dict[str, object]]
    ) -> None:
        held = plan_row("bravo", secret="bravo-typo", tenant="", cfg_hash="")
        result = build_work("\\n".join([held, plan_row("alpha")]))

        assert result.returncode == 0, result.stderr
        assert names(result) == ["alpha"]
        assert run(io.StringIO(result.stdout)) == 0
        assert [(row["event"], row["connector"]) for row in ledger_rows] == [
            ("connector.configured", "alpha"),
            ("sweep.completed", ""),
        ]

    def test_a_secret_with_a_bad_tenant_label_does_not_stop_the_record_of_the_others(
        self, tmp_path: Path, ledger_rows: list[dict[str, object]]
    ) -> None:
        tenants = ["a0000000-0000-4000-8000-000000000001", "b0000000-0000-4000-8000-000000000002"]
        secrets = [secret("alpha", tenant) for tenant in tenants] + [secret("bravo", "not-a-uuid")]
        (tmp_path / "secrets.json").write_text(json.dumps({"items": secrets}), encoding="utf-8")
        connections = [{"name": f"alpha-main-{tenant}-conn", "connectionId": f"conn-{tenant}"} for tenant in tenants]
        script = f"""
        set -uo pipefail
        export INSIGHT_NAMESPACE=example-namespace INSIGHT_TENANT_ID={tenants[0]} CONNECTORS_DIR="{tmp_path}"
        source "{ROOT}/lib/reconcile.sh"
        source "{ROOT}/lib/sweep.sh"
        kubectl() {{ case "$*" in *' get secret -l '*) cat "{tmp_path}/secrets.json" ;; *) printf '{{"items":[]}}' ;; esac; }}
        disc_load_descriptors() {{ printf 'alpha\\tdir\\t1\\tnocode\\t\\t\\tbronze_alpha\\nbravo\\tdir\\t1\\tnocode\\t\\t\\tbronze_bravo\\n'; }}
        disc_secret_borrowers() {{ :; }}
        sweep__build_work tick-1 {shlex.quote(json.dumps(connections))}
        """
        result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

        assert result.returncode == 0, result.stderr
        assert run(io.StringIO(result.stdout)) == 0
        configured = [
            (row["connector"], row["insight_tenant_id"]) for row in ledger_rows if row["event"] != "sweep.completed"
        ]
        assert configured == [("alpha", tenant) for tenant in tenants]

    def test_no_descriptor_carries_a_secret_and_the_set_is_empty(self) -> None:
        """An empty set is not an error here. The caller refuses to seal it —
        an empty snapshot and "everything was removed" are the same rows."""
        result = build_work(plan_row("alpha", source_id="", secret=""))

        assert result.returncode == 0, result.stderr
        assert names(result) == []


class TestEveryInstanceIsItsOwnRow:
    def test_every_reported_connector_carries_its_instance_identity(self) -> None:
        """The sweep refuses work whose identity is absent, so a connector
        reported without one costs the whole tick its record — including the
        connectors whose identity was there."""
        result = build_work()

        assert result.returncode == 0, result.stderr
        work = json.loads(result.stdout)
        for connector in work["connectors"]:
            assert connector["tenant_id"] == "default", connector
            assert connector["source_id"] == "main", connector

    def test_two_instances_of_one_connector_are_two_entries(self) -> None:
        """They share a name and hold separate connections. Reported once, the
        page would show one row for the pair and the instance that synced last
        would stand for both."""
        result = build_work("\\n".join([plan_row("alpha"), plan_row("alpha", source_id="second")]))

        assert result.returncode == 0, result.stderr
        work = json.loads(result.stdout)
        reported = {(c["name"], c["source_id"], c.get("connection_id")) for c in work["connectors"]}
        assert reported == {("alpha", "main", "conn-alpha"), ("alpha", "second", "conn-alpha-second")}

    def test_two_tenants_with_the_same_instance_keep_their_own_connection_and_schedule(self) -> None:
        crons = {
            "items": [
                {"metadata": {"labels": instance_labels("main", "alpha", tenant)}, "spec": {"schedules": [cron]}}
                for tenant, cron in [("default", "0 1 * * *"), ("neighbour", "0 2 * * *")]
            ]
        }
        result = build_work(
            "\\n".join([plan_row("alpha"), plan_row("alpha", tenant="neighbour")]), cronworkflows=json.dumps(crons)
        )

        assert result.returncode == 0, result.stderr
        work = json.loads(result.stdout)
        reported = {(c["tenant_id"], c.get("connection_id"), tuple(c["schedules"])) for c in work["connectors"]}
        assert reported == {
            ("default", "conn-alpha", ("0 1 * * *",)),
            ("neighbour", "conn-alpha-neighbour", ("0 2 * * *",)),
        }


SUSPENDED = "aaaaaaaa-0000-4000-8000-00000000000a"
ACTIVE = "bbbbbbbb-0000-4000-8000-00000000000b"


def tenant_work(*tenants: str) -> io.StringIO:
    connectors = [
        {"name": "example", "tenant_id": tenant, "source_id": f"main-{position}", "connection_id": f"conn-{position}"}
        for position, tenant in enumerate(tenants)
    ]
    return io.StringIO(json.dumps({"tick_id": "tick-1", "connectors": connectors, "descriptors": []}))


@pytest.mark.parametrize(
    ("tenants", "events"),
    [
        pytest.param(
            (SUSPENDED.upper(), ACTIVE), ["connector.configured", "sweep.completed"], id="one-of-two-suspended"
        ),
        pytest.param((SUSPENDED,), [], id="only-tenant-suspended"),
    ],
)
def test_the_sweep_writes_no_row_for_a_suspended_tenant(
    tenants: tuple[str, ...], events: list[str], ledger_rows: list[dict[str, object]], monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("INSIGHT_SUSPENDED_TENANTS", json.dumps([SUSPENDED]))

    assert run(tenant_work(*tenants)) == 0

    assert [row["event"] for row in ledger_rows] == events
    assert not [row for row in ledger_rows if str(row["insight_tenant_id"]).lower() == SUSPENDED]


def test_an_unreadable_suspended_list_records_nothing(
    ledger_rows: list[dict[str, object]], monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("INSIGHT_SUSPENDED_TENANTS", '["not-a-uuid"]')

    assert run(tenant_work(ACTIVE)) == 1
    assert ledger_rows == []
