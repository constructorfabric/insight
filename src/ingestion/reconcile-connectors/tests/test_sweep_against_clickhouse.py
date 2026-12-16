"""Opt-in end-to-end sweep: a stub mover, a real ClickHouse, real rows.

Pure tests cover what the planner decides; this covers what actually lands. It
exists because an empty table hides everything that matters here — a column the
insert omits, a NULL the reader cannot take, a frontier that stops a job from
ever being re-read. Every one of those passes against zero rows.

Set `SWEEP_TEST_CH_URL` and a non-empty `SWEEP_TEST_CH_PASSWORD` to run this suite.
`SWEEP_TEST_CH_USER` defaults to `default`. Use a disposable ClickHouse server.
The tests truncate `ingestion_history.sync_events` and create and drop tables
and databases.

    docker run -d --rm --name ch -p 38310:8123 \\
        -e CLICKHOUSE_USER=insight -e CLICKHOUSE_PASSWORD=insight \\
        clickhouse/clickhouse-server:25.7.5

After ClickHouse accepts connections, run these commands from the repository root:

    export SWEEP_TEST_CH_URL=http://localhost:38310
    export SWEEP_TEST_CH_USER=insight SWEEP_TEST_CH_PASSWORD=insight
    CLICKHOUSE_URL="$SWEEP_TEST_CH_URL" CLICKHOUSE_USER="$SWEEP_TEST_CH_USER" \\
    CLICKHOUSE_PASSWORD="$SWEEP_TEST_CH_PASSWORD" bash -ec '
        source src/ingestion/scripts/lib/ch-exec.sh
        run_ch <<< "CREATE DATABASE IF NOT EXISTS ingestion_history;"
        run_ch < src/ingestion/scripts/migrations/20260827000000_connector-sync-history.sql
    '
    pytest src/ingestion/reconcile-connectors/tests/test_sweep_against_clickhouse.py

`SWEEP_TEST_CH_CLUSTER=<name>` says the server is a replicated warehouse reached
through a round-robin endpoint (the cluster rig's): the sweep is then handed the
topology the reconcile CronWorkflow hands it, the fixtures take the engines and
the cluster clause the deploy hook renders, and every statement here carries
the session the ledger carries, so a fixture is on every replica before the
sweep reads it and the sweep's rows before the assertions do.
"""

from __future__ import annotations

import io
import json
import os
import sys
import threading
import urllib.parse
import urllib.request
from collections.abc import Iterator
from datetime import UTC, datetime, timedelta
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from typing import Any, ClassVar, Self

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "python"))
# sweep.__main__ imports insight_logging from the ingestion scripts package.
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))

from sweep.ledger import CLUSTER_SESSION_SETTINGS

CH_URL = os.environ.get("SWEEP_TEST_CH_URL")
CH_USER = os.environ.get("SWEEP_TEST_CH_USER", "default")  # RULE-DEFAULTS-OK: local throwaway server's own default user
CH_PASSWORD = os.environ.get("SWEEP_TEST_CH_PASSWORD")
CH_CLUSTER = os.environ.get("SWEEP_TEST_CH_CLUSTER") or None

#: The markers a migration spells its topology behind, rendered here the way
#: `lib/ch-topology.sh` renders them for the deploy hook.
REPLICATED_MARKER = "/*@@REPLICATED@@*/"
ON_CLUSTER_MARKER = "/*@@ON_CLUSTER@@*/"
REPLICATED_PREFIX = "Replicated" if CH_CLUSTER else ""
#: The clause a relation in an Atomic database takes on a cluster; a relation in
#: a Replicated database never takes it, the database replays the DDL itself.
ON_CLUSTER = f" ON CLUSTER {CH_CLUSTER}" if CH_CLUSTER else ""
#: What every statement of this harness carries on a cluster: the ledger's own
#: session, and the waits the deploy hook gives the DDL it replays here, with
#: a transport deadline past the coordinated statement's own ceiling.
HARNESS_SESSION = {
    **CLUSTER_SESSION_SETTINGS,
    "alter_sync": "2",
    "mutations_sync": "2",
    "distributed_ddl_output_mode": "throw_only_active",
    "distributed_ddl_task_timeout": "60",
}
HARNESS_TIMEOUT_SECS = 90 if CH_CLUSTER else 30

TABLE = "ingestion_history.sync_events"
CONNECTOR = "example-tracker"
TENANT = "tenant-under-test"
SOURCE = "main"
CONNECTION = "connection-under-test"
STUB_PORT = 38399
TOKEN = "stub-token"

BASE_HOUR = 8
DAY = "2026-08-27"

MIGRATIONS = Path(__file__).resolve().parents[2] / "scripts" / "migrations"

#: The databases the recovery cases plant a connector's bronze in. Dropped once
#: the cases are done: what the warehouse holds afterwards must be only what
#: its creators made.
SCRATCH_DATABASES = ("bronze_departed_tracker", "bronze_two_faced")

#: The relation as a released install holds it: no identity columns. Written out
#: rather than derived from the migration, so a future edit to the migration
#: cannot quietly redefine what "before" meant and pass this by agreeing with
#: itself.
PRE_CHANGE_DDL = f"""
CREATE TABLE {TABLE} (
    event_id         UUID DEFAULT generateUUIDv4(),
    ts               DateTime64(3, 'UTC') DEFAULT now64(3),
    tick_id          String,
    job_id           String,
    connector        LowCardinality(String),
    event            LowCardinality(String),
    status           LowCardinality(String),
    started_at       Nullable(DateTime64(3, 'UTC')),
    job_updated_at   Nullable(DateTime64(3, 'UTC')),
    duration_ms      Nullable(UInt64),
    records_reported Nullable(UInt64)
) ENGINE = {REPLICATED_PREFIX}MergeTree
PARTITION BY toYYYYMM(ts)
ORDER BY (event, connector, ts, event_id)
TTL toDateTime(ts) + INTERVAL 6 MONTH
"""


def _stamp(hour_offset: int) -> str:
    """An ISO-8601 stamp, the shape the listing sends.

    Anchored to a fixed day and offset in hours, so a test can name a moment
    before the fixtures (a negative offset) without arithmetic at the call site.
    """
    moment = datetime(2026, 8, 27, BASE_HOUR, tzinfo=UTC) + timedelta(hours=hour_offset)
    return moment.strftime("%Y-%m-%dT%H:%M:%SZ")


def _ch_stamp(iso: str) -> str:
    """The ledger's own stamp form, for a direct INSERT."""
    return iso.replace("T", " ").replace("Z", "") + ".000"


def _placed(entry: dict) -> datetime:
    """Where the real listing places an entry for its own filter.

    Its last update, or its start when it has none: a job in flight was
    measured to be served when the filter starts at or before its start, and
    withheld when the filter starts after it.
    """
    return _parse_iso(entry.get("lastUpdatedAt") or entry["startTime"])


#: Every parameter the sweep is allowed to send. A name outside it is a filter
#: the real listing would silently ignore.
_LISTING_PARAMETERS = frozenset({"jobType", "orderBy", "limit", "offset", "updatedAtStart"})


def _parse_iso(stamp: str) -> datetime:
    """Refuses anything that is not ISO-8601, so a mis-sent watermark fails the
    test rather than quietly matching every entry."""
    return datetime.fromisoformat(stamp)


def _closed_job(index: int) -> dict:
    return {
        "jobId": 500 + index,
        "connectionId": CONNECTION,
        "status": "succeeded",
        "lastUpdatedAt": _stamp(index),
        "startTime": _stamp(index),
        "duration": "PT3M10S",
        "rowsSynced": 100 * index,
    }


def _running_job() -> dict:
    """A job in flight, in the shape the listing serves one.

    It has started and it carries no update stamp at all — the mover reports
    one only once it has something to update. A stub that hands out an update
    stamp here tests a shape the listing never sends, and lets a planner that
    refuses the real one pass.
    """
    return {
        "jobId": 999,
        "connectionId": CONNECTION,
        "jobType": "sync",
        "status": "running",
        "startTime": _stamp(8),
        "duration": "PT46M18S",
        "bytesSynced": 0,
        "rowsSynced": 0,
    }


def _finished_job() -> dict:
    return {
        "jobId": 999,
        "connectionId": CONNECTION,
        "status": "failed",
        "lastUpdatedAt": _stamp(8),
        "startTime": _stamp(8),
        "duration": "PT5M",
        "rowsSynced": 0,
    }


class _StubMover:
    """The public job listing, serving only what the sweep asks it for.

    Asserts the two query parameters the sweep's correctness rests on: ascending
    update order, so a capped read leaves only NEWER jobs unread, and the
    watermark filter, so a steady tick does not re-read the whole history.

    Stricter than the real listing on one point, deliberately: the real one
    answers 200 and drops a parameter it does not recognise, so a filter under
    the wrong name reads here as a filter that works and there as no filter at
    all. This stub refuses the unknown name instead.
    """

    def __init__(self, page_size: int = 100, *, honours_filter: bool = True) -> None:
        self.oldest_first = [_closed_job(i) for i in range(7)] + [_running_job()]
        self.page_size = page_size
        #: False imitates the real listing meeting a parameter name it does not
        #: know: it answers 200 and serves the whole history unfiltered.
        self.honours_filter = honours_filter
        self.requests: list[dict[str, str]] = []
        stub = self

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                if self.headers.get("Authorization") != f"Bearer {TOKEN}":
                    self.send_error(401)
                    return
                query = urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query)
                flat = {key: value[0] for key, value in query.items()}
                stub.requests.append(flat)

                assert flat.get("orderBy") == "updatedAt|ASC", flat
                assert flat.get("jobType") == "sync", flat
                assert set(flat) <= _LISTING_PARAMETERS, flat

                entries = stub.oldest_first
                since = flat.get("updatedAtStart") if stub.honours_filter else None
                if since is not None:
                    # A real listing parses this. Comparing the two stamp forms
                    # as raw strings is what let a wrongly-formatted watermark
                    # look like a working filter.
                    edge = _parse_iso(since)
                    entries = [e for e in entries if _placed(e) >= edge]
                offset = int(flat.get("offset", "0"))
                window = entries[offset : offset + stub.page_size]

                payload = json.dumps({"data": window}).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, *args: object) -> None:
                pass

        self._server = HTTPServer(("127.0.0.1", STUB_PORT), Handler)

    def __enter__(self) -> Self:
        threading.Thread(target=self._server.serve_forever, daemon=True).start()
        return self

    def __exit__(self, *exc: object) -> None:
        self._server.shutdown()
        self._server.server_close()

    def job_finishes(self) -> None:
        self.oldest_first[-1] = _finished_job()


def _query(sql: str) -> str:
    # SAFETY: urllib honours `file://`. The URL is an opt-in env var, so the
    # scheme is pinned rather than taken on trust.
    assert CH_URL and CH_URL.startswith(("http://", "https://")), CH_URL
    url = f"{CH_URL}/"
    if CH_CLUSTER:
        url += "?" + urllib.parse.urlencode(HARNESS_SESSION)
    request = urllib.request.Request(url, data=sql.encode(), method="POST")
    request.add_header("X-ClickHouse-User", CH_USER)
    request.add_header("X-ClickHouse-Key", CH_PASSWORD)
    # nosemgrep: python.lang.security.audit.dynamic-urllib-use-detected.dynamic-urllib-use-detected
    with urllib.request.urlopen(request, timeout=HARNESS_TIMEOUT_SECS) as response:
        return response.read().decode()


def _rows(sql: str) -> list[dict]:
    raw = _query(f"{sql} FORMAT JSONEachRow")
    return [json.loads(line) for line in raw.splitlines() if line.strip()]


def _apply_migration(path: Path) -> None:
    """Run one migration the way the deploy channel runs it.

    `lib/ch-exec.sh` drops full-line `--` comments and splits on `;`, because the
    HTTP interface takes one statement per request. Mirrored rather than
    simplified: a migration this passes but that channel cannot split is a
    migration that fails at deploy time only.
    """
    body = path.read_text(encoding="utf-8")
    sql = "\n".join(line for line in body.splitlines() if not line.lstrip().startswith("--"))
    sql = sql.replace(REPLICATED_MARKER, REPLICATED_PREFIX).replace(ON_CLUSTER_MARKER, ON_CLUSTER)
    for statement in sql.split(";"):
        if statement.strip():
            _query(statement)


def _count(sql: str) -> int:
    """`UInt64` crosses JSON as a string — ClickHouse quotes it so a JS reader
    cannot silently lose precision. Every numeric assertion here goes through
    this rather than comparing against a bare int and passing by accident."""
    value = _rows(sql)[0]["n"]
    return int(value)


@pytest.mark.skipif(not CH_URL, reason="set SWEEP_TEST_CH_URL to run")
class TestSweptRowsLandAndResolve:
    entry: ClassVar[Any]

    @pytest.fixture(scope="class", autouse=True)
    @classmethod
    def _sweep_points_at_the_stubs(cls) -> None:
        """The entry point, and the environment it reads its two endpoints from.

        Imported here rather than at module scope: the import runs the package's
        own wiring, which an install without a server offered must not pay for
        only to skip every test that follows.
        """
        if not CH_PASSWORD:
            pytest.fail("SWEEP_TEST_CH_URL is set without a non-empty SWEEP_TEST_CH_PASSWORD.")
        from sweep import __main__ as entry

        cls.entry = entry
        os.environ.update(
            {
                "AIRBYTE_URL": f"http://127.0.0.1:{STUB_PORT}",
                "AIRBYTE_TOKEN": TOKEN,
                "RECONCILE_DEST_CLICKHOUSE_PROTOCOL": ("https" if CH_URL.startswith("https") else "http"),
                "RECONCILE_DEST_CLICKHOUSE_HOST": CH_URL.split("//", 1)[1].split(":")[0],
                "RECONCILE_DEST_CLICKHOUSE_PORT": CH_URL.rsplit(":", 1)[1],
                "RECONCILE_SWEEP_CLICKHOUSE_USERNAME": CH_USER,
                "RECONCILE_SWEEP_CLICKHOUSE_PASSWORD": CH_PASSWORD,
                "RECONCILE_DEST_CLICKHOUSE_CLUSTER_MODE": "true" if CH_CLUSTER else "false",
                "RECONCILE_DEST_CLICKHOUSE_CLUSTER_NAME": CH_CLUSTER or "",
            }
        )

    @pytest.fixture(scope="class", autouse=True)
    @classmethod
    def _scratch_bronze_is_dropped(cls, _sweep_points_at_the_stubs: None) -> Iterator[None]:
        yield
        for database in SCRATCH_DATABASES:
            _query(f"DROP DATABASE IF EXISTS {database}{ON_CLUSTER}")

    @pytest.fixture(autouse=True)
    def _empty_ledger(self) -> None:
        """Each case states its own history, so it starts from no rows at all."""
        _query(f"TRUNCATE TABLE {TABLE}")

    def _tick(
        self, tick_id: str, descriptors: list[dict] | None = None, *, schedule: dict[str, object] | None = None
    ) -> int:
        work = json.dumps(
            {
                "tick_id": tick_id,
                "connectors": [
                    {
                        "name": CONNECTOR,
                        "tenant_id": TENANT,
                        "source_id": SOURCE,
                        "connection_id": CONNECTION,
                        **(schedule or {}),
                    }
                ],
                "descriptors": descriptors or [],
            }
        )
        return self.entry.run(io.StringIO(work))

    def test_a_tick_before_the_schedule_migration_lands_and_defaults_to_unknown(self) -> None:
        """The table still names its tenant `tenant_id`, so the tick's tenant is
        dropped like the schedule: the row lands, and its identity stays empty."""
        try:
            _query(f"DROP TABLE {TABLE}")
            _query(f"""
                CREATE TABLE {TABLE} (
                    event_id         UUID DEFAULT generateUUIDv4(),
                    ts               DateTime64(3, 'UTC') DEFAULT now64(3),
                    tick_id          String,
                    job_id           String,
                    connector        LowCardinality(String),
                    tenant_id        LowCardinality(String),
                    source_id        LowCardinality(String),
                    event            LowCardinality(String),
                    status           LowCardinality(String),
                    started_at       Nullable(DateTime64(3, 'UTC')),
                    job_updated_at   Nullable(DateTime64(3, 'UTC')),
                    duration_ms      Nullable(UInt64),
                    records_reported Nullable(UInt64)
                ) ENGINE = {REPLICATED_PREFIX}MergeTree
                PARTITION BY toYYYYMM(ts)
                ORDER BY (event, connector, ts, event_id)
                TTL toDateTime(ts) + INTERVAL 6 MONTH
            """)

            with _StubMover():
                assert (
                    self._tick(
                        "tick-before-schedule",
                        schedule={
                            "schedules": ["0 5 * * *", "0 17 * * *"],
                            "schedule_timezone": "UTC",
                            "schedule_origin": "annotation",
                            "schedule_suspended": True,
                        },
                    )
                    == 0
                )

            assert _count(f"SELECT count() AS n FROM {TABLE} WHERE event = 'sync.completed'") == 8
            assert _count(f"SELECT count() AS n FROM {TABLE} WHERE event = 'connector.configured'") == 1
            assert _count(f"SELECT count() AS n FROM {TABLE} WHERE event = 'sweep.completed'") == 1

            _apply_migration(MIGRATIONS / "20260827000000_connector-sync-history.sql")

            rows = _rows(
                f"SELECT connector, insight_tenant_id, source_id, schedules, schedule_timezone, schedule_origin, schedule_suspended "
                f"FROM {TABLE} WHERE event = 'connector.configured'"
            )
            assert rows == [
                {
                    "connector": CONNECTOR,
                    "insight_tenant_id": "",
                    "source_id": SOURCE,
                    "schedules": [],
                    "schedule_timezone": "",
                    "schedule_origin": "",
                    "schedule_suspended": False,
                }
            ]
        finally:
            _query(f"DROP TABLE IF EXISTS {TABLE}")
            for migration in sorted(MIGRATIONS.glob("*connector-sync-history*.sql")):
                _apply_migration(migration)

    def test_a_first_sweep_lands_the_whole_retained_history(self) -> None:
        with _StubMover() as mover:
            assert self._tick("tick-a") == 0
            assert mover.requests[0].get("updatedAtStart") is None, "an empty ledger reads everything, unfiltered"

        syncs = _rows(f"SELECT job_id FROM {TABLE} WHERE event = 'sync.completed' ORDER BY job_id")
        assert len(syncs) == 8, "seven closed jobs plus the running one"

    def test_the_schedule_migration_converges_to_the_fresh_column_order_and_types(self) -> None:
        migration = MIGRATIONS / "20260827000000_connector-sync-history.sql"
        columns_query = (
            "SELECT name, type FROM system.columns "
            "WHERE database = 'ingestion_history' AND table = 'sync_events' ORDER BY position"
        )
        try:
            _query(f"DROP TABLE {TABLE}")
            _query(f"""
                CREATE TABLE {TABLE} (
                    event_id         UUID DEFAULT generateUUIDv4(),
                    ts               DateTime64(3, 'UTC') DEFAULT now64(3),
                    tick_id          String,
                    job_id           String,
                    connector        LowCardinality(String),
                    tenant_id        LowCardinality(String),
                    source_id        LowCardinality(String),
                    event            LowCardinality(String),
                    status           LowCardinality(String),
                    started_at       Nullable(DateTime64(3, 'UTC')),
                    job_updated_at   Nullable(DateTime64(3, 'UTC')),
                    duration_ms      Nullable(UInt64),
                    records_reported Nullable(UInt64)
                ) ENGINE = {REPLICATED_PREFIX}MergeTree
                PARTITION BY toYYYYMM(ts)
                ORDER BY (event, connector, ts, event_id)
                TTL toDateTime(ts) + INTERVAL 6 MONTH
            """)

            _apply_migration(migration)
            _apply_migration(migration)
            upgraded = _rows(columns_query)

            _query(f"DROP TABLE {TABLE}")
            _apply_migration(migration)
            fresh = _rows(columns_query)

            assert upgraded
            assert upgraded == fresh, "reapplying the migration must preserve the fresh column order and types"
        finally:
            _query(f"DROP TABLE IF EXISTS {TABLE}")
            for migration in sorted(MIGRATIONS.glob("*connector-sync-history*.sql")):
                _apply_migration(migration)

    @pytest.mark.parametrize("suspended", [True, False])
    def test_a_configured_schedule_preserves_suspension(self, suspended: bool) -> None:
        schedule = {
            "schedules": ["0 5 * * *"],
            "schedule_timezone": "UTC",
            "schedule_origin": "annotation",
            "schedule_suspended": suspended,
        }
        work = {
            "tick_id": "tick-schedule",
            "connectors": [
                {"name": CONNECTOR, "tenant_id": TENANT, "source_id": SOURCE, "connection_id": CONNECTION, **schedule}
            ],
        }
        with _StubMover():
            assert self.entry.run(io.StringIO(json.dumps(work))) == 0

        rows = _rows(
            f"SELECT schedules, schedule_timezone, schedule_origin, schedule_suspended "
            f"FROM {TABLE} WHERE event = 'connector.configured'"
        )
        assert rows == [schedule]

    def test_a_later_tick_reads_from_the_watermark_not_from_the_start(self) -> None:
        with _StubMover() as mover:
            self._tick("tick-a")
            mover.requests.clear()
            self._tick("tick-b")

            since = mover.requests[0].get("updatedAtStart")
            assert since is not None, "a populated ledger must filter"
            # Not merely "a stamp": one the listing can parse. The ledger's own
            # form differs by a space, and a listing handed that form filters on
            # nothing at all.
            assert _parse_iso(since).tzinfo is not None, since

    def test_the_watermark_does_not_step_over_an_unfinished_job(self) -> None:
        """It stands on the oldest OPEN job, so that job is read again.

        Standing it on the newest job recorded would leave the one most likely
        still running below the line, and the page would show it running for
        ever.
        """
        with _StubMover() as mover:
            self._tick("tick-a")
            mover.requests.clear()
            self._tick("tick-b")

        since = mover.requests[0]["updatedAtStart"]
        assert _parse_iso(since) <= _parse_iso(_stamp(8)), "the still-running job must stay at or above the watermark"

    def test_the_tick_seals_after_its_snapshot(self) -> None:
        with _StubMover():
            self._tick("tick-a")

        seal = _rows(f"SELECT tick_id, toString(ts) AS ts FROM {TABLE} WHERE event = 'sweep.completed'")
        snapshot = _rows(f"SELECT toString(max(ts)) AS ts FROM {TABLE} WHERE event = 'connector.configured'")
        assert len(seal) == 1
        assert seal[0]["ts"] >= snapshot[0]["ts"], "the seal must be written last"

    def test_a_second_tick_adds_no_row_for_a_closed_job(self) -> None:
        with _StubMover():
            self._tick("tick-a")
            self._tick("tick-b")

        closed = _rows(
            f"SELECT job_id, count() AS seen FROM {TABLE} "
            "WHERE event = 'sync.completed' AND status = 'succeeded' "
            "GROUP BY job_id HAVING seen > 1"
        )
        assert closed == [], "a job with a final account is left alone"

    def test_a_running_job_is_re_recorded_once_it_ends(self) -> None:
        """The one behaviour every other test here would pass without."""
        with _StubMover() as mover:
            self._tick("tick-a")
            mover.job_finishes()
            self._tick("tick-b")

        resolved = _rows(
            f"SELECT status, records_reported FROM {TABLE} "
            "WHERE event = 'sync.completed' AND job_id = '999' "
            "ORDER BY ts DESC LIMIT 1"
        )
        assert resolved[0]["status"] == "failed"
        assert int(resolved[0]["records_reported"]) == 0, "a reported zero is not an absence"

    def test_the_summary_resolves_to_the_newest_row_of_the_newest_job(self) -> None:
        with _StubMover() as mover:
            self._tick("tick-a")
            mover.job_finishes()
            self._tick("tick-b")

        summary = _rows(
            "SELECT connector, job_id, status FROM ("
            f"  SELECT connector, job_id, status, job_updated_at FROM {TABLE}"
            "   WHERE event = 'sync.completed'"
            "   ORDER BY job_id, ts DESC LIMIT 1 BY job_id"
            ") ORDER BY connector, job_updated_at DESC, job_id DESC LIMIT 1 BY connector"
        )
        assert len(summary) == 1
        assert summary[0]["job_id"] == "999"
        assert summary[0]["status"] == "failed"

    def test_a_job_in_flight_is_recorded_and_placed_at_its_start(self) -> None:
        """The listing sends a running job with a start and no update stamp.

        Refusing it for the missing stamp costs the state the page exists for:
        the connector would read as last synced whenever it last finished,
        while a sync is in flight or stuck.
        """
        with _StubMover():
            self._tick("tick-a")

        running = _rows(
            f"SELECT status, toString(started_at) AS started, "
            f"toString(job_updated_at) AS placed FROM {TABLE} "
            "WHERE event = 'sync.completed' AND job_id = '999'"
        )
        assert len(running) == 1, "the job in flight must be recorded"
        assert running[0]["status"] == "running"
        assert running[0]["placed"] == running[0]["started"]

    def test_no_connectors_records_nothing_at_all(self) -> None:
        """An empty configured set is indistinguishable from "all removed"."""
        with _StubMover():
            code = self.entry.run(io.StringIO(json.dumps({"tick_id": "tick-z", "connectors": []})))
        assert code == 1
        assert _count(f"SELECT count() AS n FROM {TABLE}") == 0

    def test_an_unreachable_mover_records_nothing_and_does_not_seal(self) -> None:
        """The seal dates the page, so an unread tick must not place one.

        Sealing anyway would keep `checked_at` advancing on an install whose
        mover is unreachable — the page would report that it was just checked
        for ever, and could never say recording had stopped.
        """
        # No stub server running: the listing call fails.
        code = self._tick("tick-y")
        assert code == 1, "the caller learns the tick was incomplete"
        for event in ("sync.completed", "connector.configured", "sweep.completed"):
            assert _count(f"SELECT count() AS n FROM {TABLE} WHERE event = '{event}'") == 0, (
                f"an unread tick must write no {event} row"
            )

    def test_a_listing_that_ignores_the_watermark_records_nothing(self) -> None:
        """An unapplied filter is a failed read, not a noisy one.

        Two things follow from serving the whole history, and neither survives
        a log line. Every terminal job below the watermark would be recorded
        again on every tick — the closed-job read is bounded by that same
        watermark, so it cannot filter them out. And a capped pass would stop
        short of current jobs while still sealing, dating the page as freshly
        checked on facts it never reached.
        """
        with _StubMover():
            self._tick("tick-a")
        before = _count(f"SELECT count() AS n FROM {TABLE}")
        seals = _count(f"SELECT count() AS n FROM {TABLE} WHERE event = 'sweep.completed'")

        with _StubMover(honours_filter=False):
            code = self._tick("tick-b")

        assert code == 1, "the caller learns the tick was incomplete"
        assert _count(f"SELECT count() AS n FROM {TABLE}") == before, (
            "an unfiltered listing must not re-record the history it served"
        )
        assert _count(f"SELECT count() AS n FROM {TABLE} WHERE event = 'sweep.completed'") == seals, (
            "and must not seal, or the page reports itself freshly checked"
        )

    def test_a_connector_awaiting_its_first_connection_is_still_configured(self) -> None:
        """Configured is the first thing the page answers, and it does not
        depend on whether the mover has caught up yet."""
        work = json.dumps(
            {
                "tick_id": "tick-w",
                "connectors": [
                    {"name": CONNECTOR, "tenant_id": TENANT, "source_id": SOURCE, "connection_id": CONNECTION},
                    {"name": "awaiting-connection", "tenant_id": TENANT, "source_id": SOURCE},
                ],
            }
        )
        with _StubMover():
            assert self.entry.run(io.StringIO(work)) == 0

        configured = {
            row["connector"] for row in _rows(f"SELECT connector FROM {TABLE} WHERE event = 'connector.configured'")
        }
        assert configured == {CONNECTOR, "awaiting-connection"}

    def test_two_instances_of_one_connector_land_as_separate_rows(self) -> None:
        """Both share a name and neither shares a connection, so the identity
        is the only thing in the row that tells them apart. An install running
        both has to be able to read one instance failing while the other is
        fine — under one name it would read whichever synced last."""
        sibling_connection = "connection-of-the-sibling"
        work = json.dumps(
            {
                "tick_id": "tick-i",
                "connectors": [
                    {"name": CONNECTOR, "tenant_id": TENANT, "source_id": SOURCE, "connection_id": CONNECTION},
                    {
                        "name": CONNECTOR,
                        "tenant_id": TENANT,
                        "source_id": "second",
                        "connection_id": sibling_connection,
                    },
                ],
            }
        )
        with _StubMover() as mover:
            # Newer than every fixture job, so the listing's ascending order
            # still holds with it appended.
            mover.oldest_first.append(
                {
                    "jobId": 4242,
                    "connectionId": sibling_connection,
                    "status": "failed",
                    "lastUpdatedAt": _stamp(9),
                    "startTime": _stamp(9),
                    "duration": "PT1M",
                    "rowsSynced": 0,
                }
            )
            assert self.entry.run(io.StringIO(work)) == 0

        assert (
            _count(
                f"SELECT count() AS n FROM {TABLE} WHERE event = 'connector.configured' AND connector = '{CONNECTOR}'"
            )
            == 2
        ), "one connector installed twice is two configured rows, not one"

        sibling = _rows(
            f"SELECT connector, insight_tenant_id, source_id, status FROM {TABLE} "
            "WHERE event = 'sync.completed' AND job_id = '4242'"
        )
        assert sibling[0]["connector"] == CONNECTOR
        assert sibling[0]["insight_tenant_id"] == TENANT
        assert sibling[0]["source_id"] == "second"
        assert sibling[0]["status"] == "failed"

    def _legacy_sync_row(self, job_id: str, connector: str = CONNECTOR) -> None:
        """A row in the shape the ledger wrote before it carried an identity.

        Every column named, none of the two that did not exist — which is what an
        install upgrading with months of history holds the moment the columns
        are added.
        """
        _query(
            f"INSERT INTO {TABLE} (ts, tick_id, job_id, connector, event, status, "
            "started_at, job_updated_at, duration_ms, records_reported) VALUES "
            f"(now64(3), 'old', '{job_id}', '{connector}', 'sync.completed', "
            f"'succeeded', NULL, toDateTime64('{_ch_stamp(_stamp(-2))}', 3, 'UTC'), "
            "91000, 42)"
        )

    def _legacy_columns(self, job_id: str) -> list[dict]:
        return _rows(
            "SELECT job_id, toString(ts) AS ts, connector, event, status, "
            "toString(job_updated_at) AS updated, duration_ms, records_reported "
            f"FROM {TABLE} WHERE job_id = '{job_id}'"
        )

    def _identity(self, job_id: str) -> dict:
        return _rows(f"SELECT insight_tenant_id, source_id FROM {TABLE} WHERE job_id = '{job_id}'")[0]

    def test_history_recorded_before_the_identity_existed_is_adopted(self) -> None:
        """The upgrade path, which no fresh install exercises.

        Adding the columns leaves every retained row claiming no instance, and
        the page groups by identity — so without this the connector shows twice,
        once as its months of history and once as the thing syncing now.
        """
        self._legacy_sync_row("legacy-1")
        before = self._legacy_columns("legacy-1")

        with _StubMover():
            assert self._tick("tick-h") == 0

        after = self._legacy_columns("legacy-1")
        assert len(after) == 1, "the row is given an identity, not replaced by a new one"
        assert after[0] == before[0], "nothing but the identity may change"

        identity = self._identity("legacy-1")
        assert identity["insight_tenant_id"] == TENANT
        assert identity["source_id"] == SOURCE

    def test_a_later_tick_leaves_the_adopted_history_alone(self) -> None:
        """The predicate that found the rows is the predicate that updates them,
        so a settled row is not rewritten once a tick for ever."""
        self._legacy_sync_row("legacy-1")
        with _StubMover():
            assert self._tick("tick-h") == 0
            settled = self._legacy_columns("legacy-1")
            assert self._tick("tick-i") == 0

        assert self._legacy_columns("legacy-1") == settled
        assert self._identity("legacy-1")["source_id"] == SOURCE

    def test_an_ambiguously_owned_history_keeps_its_empty_identity(self) -> None:
        """Two instances share the name, and the connection that told their jobs
        apart is not in these rows. An identity written here would be a guess
        that reads as a fact ever after."""
        self._legacy_sync_row("legacy-1")
        work = json.dumps(
            {
                "tick_id": "tick-j",
                "connectors": [
                    {"name": CONNECTOR, "tenant_id": TENANT, "source_id": SOURCE, "connection_id": CONNECTION},
                    {
                        "name": CONNECTOR,
                        "tenant_id": TENANT,
                        "source_id": "second",
                        "connection_id": "connection-of-the-sibling",
                    },
                ],
            }
        )
        with _StubMover():
            assert self.entry.run(io.StringIO(work)) == 0

        identity = self._identity("legacy-1")
        assert identity["insight_tenant_id"] == ""
        assert identity["source_id"] == ""

    def test_a_departed_connector_that_synced_and_left_nothing_stays_unidentified(self) -> None:
        """It has recorded syncs, and its identity is what says whose work those
        were. With no Secret and nothing it wrote, that is not a thing to infer
        from how other connectors happen to be named."""
        self._legacy_sync_row("legacy-2", connector="departed-tracker")

        with _StubMover():
            assert self._tick("tick-k") == 0

        identity = self._identity("legacy-2")
        assert identity["insight_tenant_id"] == ""
        assert identity["source_id"] == ""

    def test_a_departed_connector_is_recovered_from_what_it_recorded(self) -> None:
        """Its Secret is gone and its rows are not: a connector that ever moved
        one wrote the identity it ran under into it, and that outlives the
        Secret.

        The read is the half no unit test can stand in for — the relation is
        found through `system.tables` and the identity read out of it, both
        against a real server.
        """
        _query(f"CREATE DATABASE IF NOT EXISTS bronze_departed_tracker{ON_CLUSTER}")
        _query(f"DROP TABLE IF EXISTS bronze_departed_tracker.rows{ON_CLUSTER}")
        _query(
            f"CREATE TABLE bronze_departed_tracker.rows{ON_CLUSTER} "
            "(insight_tenant_id String, insight_source_id String, payload String) "
            f"ENGINE = {REPLICATED_PREFIX}MergeTree ORDER BY tuple()"
        )
        _query(f"INSERT INTO bronze_departed_tracker.rows VALUES ('{TENANT}', 'departed-tracker-reports', 'x')")
        self._legacy_sync_row("legacy-3", connector="departed-tracker")

        with _StubMover():
            code = self._tick(
                "tick-r", descriptors=[{"name": "departed-tracker", "namespace": "bronze_departed_tracker"}]
            )
        assert code == 0

        identity = self._identity("legacy-3")
        assert identity["insight_tenant_id"] == TENANT
        assert identity["source_id"] == "departed-tracker-reports", (
            "the identity must come from what the connector recorded, not from the shape of its name"
        )

    def test_the_tenant_cutover_copies_are_never_the_relation_read(self) -> None:
        """The cutover leaves `<t>__tenant_backup` / `__tenant_copy` beside a
        table, under the old column names and possibly with the most rows."""
        _query(f"CREATE DATABASE IF NOT EXISTS bronze_departed_tracker{ON_CLUSTER}")
        _query(f"DROP TABLE IF EXISTS bronze_departed_tracker.rows{ON_CLUSTER}")
        _query(
            f"CREATE TABLE bronze_departed_tracker.rows{ON_CLUSTER} "
            "(insight_tenant_id String, insight_source_id String, payload String) "
            f"ENGINE = {REPLICATED_PREFIX}MergeTree ORDER BY tuple()"
        )
        _query(f"INSERT INTO bronze_departed_tracker.rows VALUES ('{TENANT}', 'departed-tracker-reports', 'x')")
        for suffix in ("__tenant_backup", "__tenant_copy"):
            _query(f"DROP TABLE IF EXISTS bronze_departed_tracker.rows{suffix}{ON_CLUSTER}")
            _query(
                f"CREATE TABLE bronze_departed_tracker.rows{suffix}{ON_CLUSTER} "
                "(tenant_id String, source_id String, payload String) "
                f"ENGINE = {REPLICATED_PREFIX}MergeTree ORDER BY tuple()"
            )
            _query(
                f"INSERT INTO bronze_departed_tracker.rows{suffix} "
                "SELECT 'default', 'departed-tracker-reports', toString(number) FROM numbers(10)"
            )
        self._legacy_sync_row("legacy-5", connector="departed-tracker")

        with _StubMover():
            code = self._tick(
                "tick-u", descriptors=[{"name": "departed-tracker", "namespace": "bronze_departed_tracker"}]
            )
        assert code == 0

        identity = self._identity("legacy-5")
        assert identity["insight_tenant_id"] == TENANT
        assert identity["source_id"] == "departed-tracker-reports"

    def test_a_relation_holding_two_identities_recovers_nothing(self) -> None:
        """More than one is not a majority to take: it would mean the era this
        recovers from was not single-instance after all."""
        _query(f"CREATE DATABASE IF NOT EXISTS bronze_two_faced{ON_CLUSTER}")
        _query(f"DROP TABLE IF EXISTS bronze_two_faced.rows{ON_CLUSTER}")
        _query(
            f"CREATE TABLE bronze_two_faced.rows{ON_CLUSTER} (insight_tenant_id String, insight_source_id String) "
            f"ENGINE = {REPLICATED_PREFIX}MergeTree ORDER BY tuple()"
        )
        _query(f"INSERT INTO bronze_two_faced.rows VALUES ('{TENANT}', 'a'), ('{TENANT}', 'b')")
        self._legacy_sync_row("legacy-4", connector="two-faced")

        with _StubMover():
            code = self._tick("tick-t", descriptors=[{"name": "two-faced", "namespace": "bronze_two_faced"}])
        assert code == 0

        identity = self._identity("legacy-4")
        assert identity["insight_tenant_id"] == ""
        assert identity["source_id"] == ""

    def test_an_install_upgrading_with_history_keeps_its_rows_and_gains_identity(self) -> None:
        """The whole upgrade path in one case: the relation in its pre-change
        shape, a row already in it, the migrations, then a tick.

        A fresh install exercises none of this — it creates the relation already
        carrying the columns — and CI builds from scratch every time, so this is
        the only place the path an install with months of history actually takes
        is run at all.
        """
        # The relation this case rebuilds is the one every later case reads, and
        # `_empty_ledger` only truncates it. Put back from the migrations whatever
        # happens, so a failure between the two leaves the next case the table
        # the deploy hook creates rather than this one's pre-change shape.
        try:
            _query(f"DROP TABLE {TABLE}")
            _query(PRE_CHANGE_DDL)
            _query(
                f"INSERT INTO {TABLE} (ts, tick_id, job_id, connector, event, status, "
                "started_at, job_updated_at, duration_ms, records_reported) VALUES "
                f"(now64(3), 'old', 'kept', '{CONNECTOR}', 'sync.completed', 'succeeded', "
                f"NULL, toDateTime64('{_ch_stamp(_stamp(-2))}', 3, 'UTC'), 91000, 42)"
            )

            for migration in sorted(MIGRATIONS.glob("*connector-sync-history*.sql")):
                _apply_migration(migration)

            migrated = self._legacy_columns("kept")
            assert len(migrated) == 1, "the row survives the migration"
            assert self._identity("kept") == {"insight_tenant_id": "", "source_id": ""}, (
                "the migration adds the columns; only the reconcile tick can know "
                "which instance this install actually has"
            )

            with _StubMover():
                assert self._tick("tick-u") == 0

            assert self._legacy_columns("kept") == migrated, (
                "the same row, not a replacement — nothing but the identity may change"
            )
            assert self._identity("kept") == {"insight_tenant_id": TENANT, "source_id": SOURCE}
        finally:
            _query(f"DROP TABLE IF EXISTS {TABLE}")
            for migration in sorted(MIGRATIONS.glob("*connector-sync-history*.sql")):
                _apply_migration(migration)

    def test_the_seal_keeps_the_empty_identity_it_is_meant_to_have(self) -> None:
        """It is about the tick, not about anything that synced."""
        with _StubMover():
            assert self._tick("tick-l") == 0

        seal = _rows(f"SELECT insight_tenant_id, source_id FROM {TABLE} WHERE event = 'sweep.completed'")
        assert seal[0]["insight_tenant_id"] == ""
        assert seal[0]["source_id"] == ""

    def test_a_job_that_fell_below_the_read_start_stops_reading_as_running(self) -> None:
        """The floor's own cost, paid honestly.

        A job open longer than the floor will never be asked about again, so its
        last provisional word would otherwise stand as the page's answer for
        ever — the page reporting a sync as running long after it stopped being
        visible. The sweep records what is true instead: its state can no longer
        be read.
        """
        stale = _stamp(-24 * 60)
        _query(
            f"INSERT INTO {TABLE} (ts, tick_id, job_id, connector, event, status, "
            "started_at, job_updated_at, duration_ms, records_reported) VALUES "
            f"(now64(3), 'old', 'stranded', '{CONNECTOR}', 'sync.completed', 'running', "
            f"NULL, toDateTime64('{_ch_stamp(stale)}', 3, 'UTC'), NULL, NULL)"
        )
        with _StubMover():
            # Two ticks: the read start is resolved before this tick's rows
            # land, so the floor only moves past the stranded job once newer
            # jobs are recorded. One tick of delay, and it settles itself.
            self._tick("tick-a")
            self._tick("tick-b")

        resolved = _rows(
            f"SELECT status FROM {TABLE} WHERE event = 'sync.completed' "
            "AND job_id = 'stranded' ORDER BY ts DESC LIMIT 1"
        )
        assert resolved[0]["status"] == "unknown", "a job the sweep can no longer see must not keep reading as running"

    def test_a_stranded_job_is_marked_once_and_not_every_tick(self) -> None:
        """`unknown` is what stops the job being named again.

        The marker is a row like any other, so without excluding an
        already-marked job from the search the sweep would write one per tick for
        ever. `unknown` earns its place in that exclusion here and nowhere else:
        it stays NON-terminal for coverage, because an unreadable status is one
        to keep re-reading while the job is still in the window.
        """
        stale = _stamp(-24 * 60)
        _query(
            f"INSERT INTO {TABLE} (ts, tick_id, job_id, connector, event, status, "
            "started_at, job_updated_at, duration_ms, records_reported) VALUES "
            f"(now64(3), 'old', 'stranded', '{CONNECTOR}', 'sync.completed', 'running', "
            f"NULL, toDateTime64('{_ch_stamp(stale)}', 3, 'UTC'), NULL, NULL)"
        )
        with _StubMover():
            self._tick("tick-a")
            self._tick("tick-b")
            self._tick("tick-c")

        markers = _count(f"SELECT count() AS n FROM {TABLE} WHERE job_id = 'stranded' AND status = 'unknown'")
        assert markers == 1, "the marker must settle, not repeat"

    def test_a_stuck_open_job_does_not_pin_the_watermark_for_ever(self) -> None:
        """One job that can never close would otherwise drag the read start back
        to its own creation time on every tick, until more jobs than a tick may
        read sit above it and the newest syncs stop being read at all."""
        stale = _stamp(-24 * 60)  # a month back, in the same shape the mover sends
        _query(
            f"INSERT INTO {TABLE} (ts, tick_id, job_id, connector, event, status, "
            "started_at, job_updated_at, duration_ms, records_reported) VALUES "
            f"(now64(3), 'old', 'stuck', '{CONNECTOR}', 'sync.completed', 'running', "
            f"NULL, toDateTime64('{_ch_stamp(stale)}', 3, 'UTC'), NULL, NULL)"
        )
        with _StubMover() as mover:
            self._tick("tick-a")
            mover.requests.clear()
            self._tick("tick-b")

        since = _parse_iso(mover.requests[0]["updatedAtStart"])
        assert since > _parse_iso(stale), "the stuck job must not hold the read start at its own creation time"
