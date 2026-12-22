import { describe, expect, it } from "vitest";
import type { ConnectorRun } from "@/api/connector-health-client";
import { describeRunState } from "./connector-run-view";
import {
  describeRun,
  historyPriority,
  isActiveRun,
  projectRun,
  runDuration,
  stageFailureReason,
} from "./connector-runs";

const run: ConnectorRun = {
  sync_id: "jira",
  status: "loading",
  started_at: "2026-11-20T01:00:00Z",
  stages: [],
};
const now = "2026-11-20T01:03:00Z";
const at = (minute: number) =>
  new Date(Date.parse(run.started_at) + minute * 60_000).toISOString();

describe("connector run state", () => {
  it("excludes a superseded Bronze attempt from an observed retry", () => {
    const stages: ConnectorRun["stages"] = [
      {
        stage: "bronze",
        attempt: 1,
        status: "cancelled",
        finished_at: at(100),
        waits: [],
      },
      {
        stage: "bronze",
        attempt: 2,
        status: "succeeded",
        started_at: at(100),
        finished_at: at(160),
      },
      {
        stage: "transform-legacy",
        attempt: 1,
        status: "succeeded",
        started_at: at(160),
        finished_at: at(165),
      },
    ];
    for (const attempts of [stages, stages.toReversed()]) {
      const retry = {
        ...run,
        status: "succeeded",
        execution_started_at: at(100),
        finished_at: at(165),
        stages: attempts,
      };
      expect(runDuration(retry, at(180))).toBe("1h 5m");
      expect(projectRun(retry).duration_ms).toBe(3_900_000);
    }
  });

  it.each([
    [0, "1h 5m", 3_900_000],
    [10, "55m 0s", 3_300_000],
  ] as const)(
    "includes an unobserved Bronze start before a transformation after %i minutes queued",
    (minutes, text, duration) => {
      const finished: ConnectorRun = {
        ...run,
        status: "succeeded",
        finished_at: at(65),
        duration_ms: 300_000,
        stages: [
          {
            stage: "bronze",
            attempt: 1,
            status: "succeeded",
            finished_at: at(60),
            waits: minutes
              ? [
                  {
                    kind: "connection",
                    started_at: run.started_at,
                    ended_at: at(minutes),
                  },
                ]
              : [],
          },
          {
            stage: "transform-staging",
            attempt: 1,
            status: "succeeded",
            started_at: at(60),
            finished_at: at(65),
          },
        ],
      };
      expect(runDuration(finished, at(90))).toBe(text);
      expect(projectRun(finished).duration_ms).toBe(duration);
    }
  );

  it("omits duration when cancelled during the initial wait", () => {
    const queued = new Date(Date.parse(run.started_at) + 2_000).toISOString();
    const cancelled: ConnectorRun = {
      ...run,
      status: "cancelled",
      finished_at: now,
      duration_ms: 2_000,
      stages: [
        {
          stage: "bronze",
          attempt: 1,
          status: "cancelled",
          queued_at: queued,
          finished_at: now,
          waits: [{ kind: "connection", started_at: queued, ended_at: now }],
        },
      ],
    };
    expect(runDuration(cancelled, now)).toBe("—");
    expect(projectRun(cancelled).duration_ms).toBeNull();
  });

  it.each([
    [0, "3m 0s", 180_000],
    [60_000, "2m 0s", 120_000],
  ] as const)(
    "keeps elapsed time without stage starts and excludes %i ms of initial wait",
    (wait, text, duration) => {
      const waits = wait
        ? [
            {
              kind: "lock" as const,
              started_at: run.started_at,
              ended_at: new Date(
                Date.parse(run.started_at) + wait
              ).toISOString(),
            },
          ]
        : [];
      const finished = {
        ...run,
        status: "succeeded",
        finished_at: now,
        duration_ms: 180_000,
        stages: [
          {
            stage: "transform-legacy",
            attempt: 1,
            status: "succeeded",
            finished_at: now,
            waits,
          },
        ],
      };
      expect(runDuration(finished, now)).toBe(text);
      expect(projectRun(finished).duration_ms).toBe(duration);
      expect(runDuration(projectRun(finished), now)).toBe(text);
      expect(runDuration({ ...finished, finished_at: null }, now)).toBe(
        "3m 0s"
      );
    }
  );

  it.each([
    [
      "airbyte_launch_rejected",
      "The sync did not start. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
    [
      "airbyte_launch_unconfirmed",
      "The start of the sync was not confirmed. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
    [
      "airbyte_launch_unreadable",
      "The start of the sync was not confirmed. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
    [
      "airbyte_job_failed",
      "The data load failed. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
    [
      "airbyte_job_cancelled",
      "The data load was cancelled. The next scheduled sync tries again.",
    ],
    [
      "clickhouse_memory_limit",
      "The sync ran out of memory. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
    [
      "clickhouse_user_memory_limit",
      "Syncs that ran at the same time used all their shared memory. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
    [
      "clickhouse_server_memory_pressure",
      "The data store ran out of memory. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
    [
      "pod_oom",
      "The sync ran out of memory. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
    [
      "source_pod_oom",
      "The read from the source ran out of memory. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
    ["workflow_not_found", "The sync record could not be found"],
    ["wait_timeout", "Waited over 6 hours"],
    [
      "clickhouse_query_error:47:UNKNOWN_IDENTIFIER",
      "A metric could not be computed. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
    [
      "clickhouse_query_error:62:SYNTAX_ERROR",
      "A metric could not be computed. The next scheduled sync tries again. If this repeats, ask your operator.",
    ],
  ])("gives %s its specific failure text", (reason, expected) => {
    expect(
      stageFailureReason({
        stage: "bronze",
        attempt: 1,
        status: "failed",
        reason,
      })
    ).toBe(expected);
  });

  it.each([
    ["failed", "stage_failed", null],
    ["wait_timeout", null, "Waited over 6 hours"],
  ] as const)("explains %s with %s", (status, reason, expected) => {
    expect(
      stageFailureReason({
        stage: "transform-legacy",
        attempt: 1,
        status,
        reason,
      })
    ).toBe(expected);
  });
  it.each([
    ["queued", "Queued"],
    ["starting", "Queued"],
    ["loading", "Running"],
    ["transforming", "Running"],
    ["checking_start", "Queued"],
    ["wait_warning", "Queued"],
    ["wait_timeout", "Failed"],
    ["running", "Running"],
    ["succeeded", "Succeeded"],
    ["failed", "Failed"],
    ["not_started", "Failed"],
    ["cancelled", "Cancelled"],
    ["unknown", "Unknown"],
    ["constructor", "Unknown"],
  ])("labels %s as %s", (status, label) =>
    expect(describeRun(status).label).toBe(label)
  );

  it("uses the wait kind for priority and warning on the same stage", () => {
    const asOf = "2026-11-20T08:00:00Z";
    const queued = (kind: "connection" | "lock"): ConnectorRun => ({
      ...run,
      status: "queued",
      stages: [
        {
          stage: "transform-staging",
          attempt: 1,
          status: "queued",
          queued_at: run.started_at,
          waits: [{ kind, started_at: run.started_at }],
        },
      ],
    });
    const connection = queued("connection");
    const writer = queued("lock");
    expect(historyPriority(connection)).toBeGreaterThan(
      historyPriority(writer)
    );
    expect(describeRunState(connection, asOf).tone).toBe("idle");
    expect(describeRunState(writer, asOf).tone).toBe("failing");
  });

  it("keeps one queued label and explains the current Argo or placement wait", () => {
    const queued_at = "2026-11-20T01:00:00Z";
    const reasons = [
      [
        "transform-staging",
        "lock",
        { holder: "another-sync" },
        "Waiting for another sync to finish",
      ],
      [
        "bronze",
        "connection",
        { holder_started_at: "2026-11-20T01:30:00+02:00" },
        "Waiting for the sync that started at 19 Nov 2026 · 23:30:00 UTC",
      ],
      ["bronze", "connection", {}, "Waiting for another sync to finish"],
      ["transform-staging", "lock", {}, "Waiting for another sync to finish"],
      ["bronze", "placement", {}, "Waiting for free resources"],
    ] as const;
    for (const [stage, kind, detail, reason] of reasons) {
      const view = describeRunState(
        {
          ...run,
          status: "queued",
          stages: [
            {
              stage,
              attempt: 1,
              status: "queued",
              queued_at,
              waits: [{ kind, started_at: queued_at, ...detail }],
            },
          ],
        },
        now
      );
      expect(view.label).toBe("Queued");
      expect(view.queueReasons).toEqual([reason]);
    }
  });

  it("keeps a retried execution active after the previous Bronze attempt failed", () => {
    const reopened = projectRun({
      ...run,
      status: "starting",
      execution_started_at: now,
      stages: [
        {
          stage: "bronze",
          attempt: 1,
          status: "not_started",
          reason: "airbyte_launch_rejected",
          finished_at: run.started_at,
        },
      ],
    });
    expect(reopened.stages).toHaveLength(1);
    expect(
      projectRun({
        ...reopened,
        stages: [
          {
            stage: "transform-legacy",
            attempt: 1,
            status: "succeeded",
            finished_at: run.started_at,
          },
        ],
      }).status
    ).toBe("starting");
    expect(isActiveRun(reopened)).toBe(true);
    expect(reopened.status).toBe("starting");
  });

  it("treats not_started as terminal without a finish timestamp", () => {
    expect(isActiveRun({ ...run, status: "not_started" })).toBe(false);
  });

  it("uses the observation clock for an open run and the measured duration for a closed one", () => {
    expect(runDuration(run, now)).toBe("3m 0s so far");
    expect(runDuration({ ...run, duration_ms: 45_000 }, now)).toBe(
      "45s so far"
    );
    expect(
      runDuration({ ...run, status: "failed", duration_ms: 12_000 }, now)
    ).toBe("12s");
    expect(runDuration({ ...run, status: "succeeded" }, now)).toBe("—");
    expect(runDuration({ ...run, status: "unknown" }, now)).toBe("—");
    expect(runDuration({ ...run, started_at: "garbage" }, now)).toBe("—");
    expect(isActiveRun({ ...run, finished_at: now })).toBe(false);
    expect(isActiveRun({ ...run, status: "unknown" })).toBe(true);
  });
});
