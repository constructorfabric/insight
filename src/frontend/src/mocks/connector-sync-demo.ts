import { http, HttpResponse } from "msw";

import type {
  ConnectorRun,
  ConnectorRunStage,
} from "@/api/connector-health-client";
import { CONNECTORS_BASE } from "@/api/connectors-client";
import { createConnectorScheduleMocks } from "./connector-schedules";

const tenant = "00000000-0000-0000-0000-000000000001";
const storageKey = "insight-local-sync-demo";
const phases = [
  "bronze",
  "transform-staging",
  "identity-seed",
  "transform-legacy",
];

const demoConnections = [
  {
    connector: "github",
    sourceId: "github-main",
    cron: "0 6 * * *",
    paused: false,
    records: 2481,
  },
  {
    connector: "github",
    sourceId: "github-docs",
    cron: "0 6 * * *",
    paused: true,
    records: 614,
  },
  {
    connector: "jira",
    sourceId: "jira-main",
    cron: "0 */4 * * *",
    paused: false,
    records: 1532,
  },
  {
    connector: "slack",
    sourceId: "slack-main",
    cron: "30 7 * * *",
    paused: false,
    records: 3900,
  },
];
const connectionKey = (connector: string, sourceId: string) =>
  `${connector}/${sourceId}`;
const suspensionKey = (connector: string, sourceId: string) =>
  `${storageKey}/suspension/${connectionKey(connector, sourceId)}`;

const scheduleMocks = createConnectorScheduleMocks(
  (connector, sourceId, suspended) => {
    window.sessionStorage.setItem(
      suspensionKey(connector, sourceId),
      String(suspended)
    );
  }
);

function demoSchedule(entry: (typeof demoConnections)[number]) {
  const { connector, sourceId, paused, cron } = entry;
  const override = window.sessionStorage.getItem(
    suspensionKey(connector, sourceId)
  );
  return scheduleMocks.summary(connector, sourceId, {
    suspended: override === null ? paused : override === "true",
    crons: [cron],
    timezone: "UTC",
    origin: "descriptor",
  });
}

interface DemoRun {
  id: string;
  started: number;
  completes: number;
  cancelAt?: number;
  records: number;
}

const iso = (ms: number) => new Date(ms).toISOString();
const terminalAt = (run: DemoRun) =>
  Math.min(run.cancelAt ?? Infinity, run.completes);

function state(): Record<string, DemoRun[]> {
  const saved = window.sessionStorage.getItem(storageKey);
  if (saved) return JSON.parse(saved) as Record<string, DemoRun[]>;

  const now = Date.now();
  const result = Object.fromEntries(
    demoConnections.map((entry, index) => {
      const finished = now - (index + 1) * 1_800_000;
      const runs: DemoRun[] = [
        {
          id: crypto.randomUUID(),
          started: finished - 16_000,
          completes: finished,
          records: entry.records,
        },
      ];
      if (entry.connector === "jira") {
        runs.unshift({
          id: crypto.randomUUID(),
          started: now - 7_000,
          completes: now + 90_000,
          records: entry.records,
        });
      }
      return [connectionKey(entry.connector, entry.sourceId), runs];
    })
  );
  save(result);
  return result;
}

function save(runs: Record<string, DemoRun[]>) {
  window.sessionStorage.setItem(storageKey, JSON.stringify(runs));
}

function view(run: DemoRun, now: number): ConnectorRun {
  const end = terminalAt(run);
  const finished = now >= end;
  const cancelled = end < run.completes;
  const observed = Math.min(now, end);
  const startOffsets = [4_000, 10_000, 13_000, 15_000];
  const finishOffsets = [10_000, 13_000, 15_000, run.completes - run.started];
  const stageRows: ConnectorRunStage[] = phases.flatMap((stage, index) => {
    const started = run.started + startOffsets[index];
    const ended = run.started + finishOffsets[index];
    if (index > 0 && observed < started) return [];
    const status =
      observed >= ended
        ? "succeeded"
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
      },
    ];
  });
  const status = finished
    ? cancelled
      ? "cancelled"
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

function demoSummary(now: Date) {
  const runs = state();
  return demoConnections.map((entry) => {
    const { connector, sourceId } = entry;
    const history = runs[connectionKey(connector, sourceId)].map((run) =>
      view(run, +now)
    );
    return {
      connector,
      tenant_id: tenant,
      source_id: sourceId,
      configured: true,
      ...demoSchedule(entry),
      latest_run: history[0],
      last_successful_run: history.find((run) => run.status === "succeeded"),
    };
  });
}

const runPath = `${CONNECTORS_BASE}/connectors/:connector/:sourceId/syncs`;
const problem = (detail: string, status: number) =>
  HttpResponse.json({ detail }, { status });

const demoSyncHandlers = [
  http.post(runPath, ({ params, request }) => {
    const connector = String(params.connector);
    const sourceId = String(params.sourceId);
    const runs = state();
    const history = runs[connectionKey(connector, sourceId)];
    if (!history) return problem("Connection not found.", 404);
    const requestId = request.headers.get("Idempotency-Key");
    if (!requestId) return problem("An idempotency key is required.", 400);
    const known = history.find(({ id }) => id === requestId);
    if (known)
      return HttpResponse.json(view(known, Date.now()), { status: 202 });
    if (scheduleMocks.read(connector, sourceId).live?.suspended)
      return problem("Resume the schedule to start a sync.", 409);

    const now = Date.now();
    const latest = history[0];
    if (latest && terminalAt(latest) > now)
      return problem("The sync is already running.", 409);
    const active: DemoRun = {
      id: requestId,
      started: now,
      completes: now + 16_000,
      records: history.at(-1)?.records ?? 1000,
    };
    history.unshift(active);
    save(runs);
    return HttpResponse.json(view(active, now), { status: 202 });
  }),
  http.post(`${runPath}/:runId/cancel`, async ({ params, request }) => {
    const { execution_started_at } = (await request.json()) as {
      execution_started_at?: string;
    };
    const runs = state();
    const history =
      runs[connectionKey(String(params.connector), String(params.sourceId))];
    const run = history?.find(({ id }) => id === params.runId);
    if (!run) return problem("Sync run not found.", 404);
    if (Date.parse(execution_started_at ?? "") !== run.started)
      return problem("The sync changed. Reload the page and try again.", 409);
    const now = Date.now();
    if (terminalAt(run) > now && run.cancelAt === undefined) {
      run.cancelAt = now + 1_600;
      save(runs);
    }
    return HttpResponse.json(view(run, now), { status: 202 });
  }),
];

function demoHistory(connector: string, sourceId: string | null) {
  const runs = state();
  const history = sourceId
    ? (runs[connectionKey(connector, sourceId)] ?? [])
    : demoConnections
        .filter((entry) => entry.connector === connector)
        .flatMap((entry) => runs[connectionKey(connector, entry.sourceId)]);
  const now = Date.now();
  return history
    .map((run) => view(run, now))
    .sort((left, right) => right.started_at.localeCompare(left.started_at));
}

const handlers = [
  ...demoSyncHandlers,
  ...scheduleMocks.handlers,
  http.get(`${CONNECTORS_BASE}/connector-health`, () => {
    const now = new Date();
    return HttpResponse.json({
      as_of: now.toISOString(),
      checked_at: now.toISOString(),
      typical_read_interval_ms: 15 * 60_000,
      history_available: true,
      sync_actions_available: true,
      connectors: demoSummary(now),
    });
  }),
  http.get(
    `${CONNECTORS_BASE}/connector-health/:connector/syncs`,
    ({ params, request }) => {
      const connector = String(params.connector);
      const sourceId = new URL(request.url).searchParams.get("source_id");
      return HttpResponse.json({
        connector,
        window: 50,
        syncs: [],
        runs: demoHistory(connector, sourceId),
      });
    }
  ),
];

export function createConnectorSyncDemoHandlers() {
  demoConnections.forEach(demoSchedule);
  return handlers;
}
