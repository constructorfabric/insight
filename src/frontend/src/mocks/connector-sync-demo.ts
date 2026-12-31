import { http, HttpResponse } from "msw";

import type {
  ConnectorHealth,
  ConnectorRun,
  ConnectorRunStage,
} from "@/api/connector-health-client";
import { CONNECTORS_BASE } from "@/api/connectors-client";
import type { MockConnection } from "./connector-instances";
import type { createConnectorScheduleMocks } from "./connector-schedules";

const tenant = "00000000-0000-0000-0000-000000000001";
const phases = [
  "bronze",
  "transform-staging",
  "identity-seed",
  "transform-legacy",
];
const RUN_MS = 16_000;
const RECORDS = 1200;

interface DemoRun {
  id: string;
  started: number;
  completes: number;
  cancelAt?: number;
  fails?: boolean;
  records: number;
}

type RunOwner = Pick<MockConnection, "connector" | "sourceId" | "createdAt">;

const SEEDED_FAILURES = new Set([
  "github/github-example-corp",
  "jira/jira-example-ops",
]);
const SEEDED_CANCELLATION = "zoom-joined/main";

const iso = (ms: number) => new Date(ms).toISOString();
const terminalAt = (run: DemoRun) =>
  Math.min(run.cancelAt ?? Infinity, run.completes);
const connectionKey = (connector: string, sourceId: string) =>
  `${connector}/${sourceId}`;

function view(run: DemoRun, now: number): ConnectorRun {
  const end = terminalAt(run);
  const finished = now >= end;
  const cancelled = end < run.completes;
  const failed = finished && !cancelled && run.fails === true;
  const observed = Math.min(now, end);
  const startOffsets = [4_000, 10_000, 13_000, 15_000];
  const finishOffsets = [10_000, 13_000, 15_000, run.completes - run.started];
  const stageRows: ConnectorRunStage[] = phases.flatMap((stage, index) => {
    const started = run.started + startOffsets[index];
    const ended = run.started + finishOffsets[index];
    if (index > 0 && observed < started) return [];
    const status =
      observed >= ended
        ? failed && index === phases.length - 1
          ? "failed"
          : "succeeded"
        : observed >= started
          ? finished
            ? "cancelled"
            : "running"
          : finished
            ? "cancelled"
            : "queued";
    return [
      {
        stage,
        status,
        attempt: 1,
        queued_at: iso(index === 0 ? run.started : started),
        started_at: observed >= started ? iso(started) : null,
        finished_at:
          status === "succeeded" ? iso(ended) : finished ? iso(end) : null,
        duration_ms: status === "succeeded" ? ended - started : null,
        waits:
          index === 0 && observed < started
            ? [{ kind: "placement", started_at: iso(run.started) }]
            : [],
        reason:
          status === "failed" ? "clickhouse_query_error:62:SYNTAX_ERROR" : null,
      },
    ];
  });
  const status = finished
    ? cancelled
      ? "cancelled"
      : failed
        ? "failed"
        : "succeeded"
    : run.cancelAt !== undefined
      ? "cancelling"
      : observed < run.started + 4000
        ? "queued"
        : observed < run.started + 10_000
          ? "loading"
          : "transforming";
  return {
    sync_id: run.id,
    status,
    started_at: iso(run.started),
    execution_started_at: iso(run.started),
    finished_at: finished ? iso(end) : null,
    duration_ms: finished ? end - run.started : null,
    records_reported: observed >= run.started + 10_000 ? run.records : null,
    stages: stageRows,
  };
}

function rankOf({ condition, latest_run }: ConnectorHealth): number {
  if (condition?.connection.state === "failed") return 1;
  if (latest_run?.status === "failed") return 2;
  return latest_run ? 3 : 4;
}

function inServiceOrder(rows: ConnectorHealth[]): ConnectorHealth[] {
  const groups = Map.groupBy(
    rows,
    (row) => `${row.included_with ?? row.connector}/${row.source_id}`
  );
  const rank = (group: ConnectorHealth[]) => Math.min(...group.map(rankOf));
  const newest = (group: ConnectorHealth[]) =>
    Math.max(
      ...group.map(
        ({ latest_run }) => Date.parse(latest_run?.started_at ?? "") || 0
      )
    );
  return [...groups.values()]
    .sort((a, b) => rank(a) - rank(b) || newest(b) - newest(a))
    .flat();
}

const problem = (detail: string, status: number) =>
  HttpResponse.json({ detail }, { status });

export function createConnectorSyncDemo(
  connections: () => MockConnection[],
  schedules: ReturnType<typeof createConnectorScheduleMocks>
) {
  const runs = new Map<string, DemoRun[]>();

  function historyOf({ connector, sourceId, createdAt }: RunOwner): DemoRun[] {
    const key = connectionKey(connector, sourceId);
    let history = runs.get(key);
    if (!history) {
      const finished = Date.now() - (runs.size + 1) * 1_800_000;
      history =
        finished - RUN_MS > createdAt
          ? [
              {
                id: crypto.randomUUID(),
                started: finished - RUN_MS,
                completes: finished,
                cancelAt:
                  key === SEEDED_CANCELLATION ? finished - 4_000 : undefined,
                fails: SEEDED_FAILURES.has(key),
                records: RECORDS,
              },
            ]
          : [];
      runs.set(key, history);
    }
    return history;
  }

  function start(owner: RunOwner, id: string = crypto.randomUUID()): DemoRun {
    const now = Date.now();
    const run: DemoRun = {
      id,
      started: now,
      completes: now + RUN_MS,
      records: RECORDS,
    };
    historyOf(owner).unshift(run);
    return run;
  }

  function summaryRow(
    connection: MockConnection,
    now: number
  ): ConnectorHealth {
    const { connector, sourceId, cron, row, actions, unapplied } = connection;
    const history = historyOf(connection).map((run) => view(run, now));
    const finished = history.find(
      ({ status }) => status === "succeeded" || status === "failed"
    );
    const manual = schedules.read(connector, sourceId).suspension.manual;
    return {
      connector,
      tenant_id: tenant,
      source_id: sourceId,
      configured: true,
      ...schedules.summary(connector, sourceId, {
        suspended: manual || unapplied,
        crons: [cron],
        timezone: "UTC",
        origin: "descriptor",
      }),
      ...row,
      actions,
      last_sync: finished
        ? {
            job_id: finished.sync_id,
            status: finished.status,
            started_at: finished.started_at,
            duration_ms: finished.duration_ms,
            records_reported: finished.records_reported,
          }
        : null,
      latest_run: history[0] ?? null,
      last_successful_run:
        history.find((run) => run.status === "succeeded") ?? null,
    };
  }

  const runPath = `${CONNECTORS_BASE}/connectors/:connector/:sourceId/syncs`;

  const handlers = [
    http.post(runPath, ({ params, request }) => {
      const connector = String(params.connector);
      const sourceId = String(params.sourceId);
      const connection = connections().find(
        (entry) => entry.connector === connector && entry.sourceId === sourceId
      );
      if (!connection) return problem("Connection not found.", 404);
      const requestId = request.headers.get("Idempotency-Key");
      if (!requestId) return problem("An idempotency key is required.", 400);
      const history = historyOf(connection);
      const known = history.find(({ id }) => id === requestId);
      if (known)
        return HttpResponse.json(view(known, Date.now()), { status: 202 });
      if (!connection.actions.includes("sync_now"))
        return problem("A sync cannot start now.", 409);

      const now = Date.now();
      const latest = history[0];
      if (latest && terminalAt(latest) > now)
        return problem("The sync is already running.", 409);
      return HttpResponse.json(view(start(connection, requestId), now), {
        status: 202,
      });
    }),
    http.post(`${runPath}/:runId/cancel`, async ({ params, request }) => {
      const { execution_started_at } = (await request.json()) as {
        execution_started_at?: string;
      };
      const history = runs.get(
        connectionKey(String(params.connector), String(params.sourceId))
      );
      const run = history?.find(({ id }) => id === params.runId);
      if (!run) return problem("Sync run not found.", 404);
      if (Date.parse(execution_started_at ?? "") !== run.started)
        return problem("The sync changed. Reload the page and try again.", 409);
      const now = Date.now();
      if (terminalAt(run) > now && run.cancelAt === undefined)
        run.cancelAt = now + 1_600;
      return HttpResponse.json(view(run, now), { status: 202 });
    }),
    ...schedules.handlers,
    http.get(`${CONNECTORS_BASE}/connector-health`, () => {
      const now = new Date();
      return HttpResponse.json({
        as_of: now.toISOString(),
        checked_at: now.toISOString(),
        typical_read_interval_ms: 15 * 60_000,
        history_available: true,
        sync_actions_available: true,
        connectors: inServiceOrder(
          connections().map((connection) => summaryRow(connection, +now))
        ),
      });
    }),
    http.get(
      `${CONNECTORS_BASE}/connector-health/:connector/syncs`,
      ({ params, request }) => {
        const connector = String(params.connector);
        const sourceId = new URL(request.url).searchParams.get("source_id");
        const now = Date.now();
        const history = sourceId
          ? (runs.get(connectionKey(connector, sourceId)) ?? [])
          : [];
        return HttpResponse.json({
          connector,
          window: 50,
          syncs: [],
          runs: history.map((run) => view(run, now)),
        });
      }
    ),
  ];

  return { handlers, start };
}
