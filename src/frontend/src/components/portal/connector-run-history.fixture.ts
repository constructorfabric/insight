import type { ConnectorRun } from "@/api/connector-health-client";

export const asOf = "2026-01-15T12:00:00Z";

export const running: ConnectorRun = {
  sync_id: "active",
  started_at: "2026-01-15T11:10:00Z",
  status: "loading",
  stages: [
    {
      stage: "bronze",
      attempt: 1,
      status: "loading",
      queued_at: "2026-01-15T11:10:00Z",
      started_at: "2026-01-15T11:15:00Z",
    },
  ],
};

export const starting: ConnectorRun = {
  ...running,
  status: "starting",
  stages: [
    {
      stage: "bronze",
      attempt: 1,
      status: "starting",
      queued_at: running.started_at,
    },
  ],
};

export const finished: ConnectorRun = {
  sync_id: "finished",
  status: "succeeded",
  started_at: "2026-01-15T10:00:00Z",
  finished_at: "2026-01-15T11:00:00Z",
  duration_ms: 3_600_000,
  stages: [
    {
      stage: "transform-legacy",
      attempt: 1,
      status: "succeeded",
      queued_at: "2026-01-15T10:00:00Z",
      finished_at: "2026-01-15T11:00:00Z",
    },
  ],
};

export const waiting: ConnectorRun = {
  sync_id: "scheduled",
  started_at: "2026-01-15T11:40:00Z",
  status: "queued",
  stages: [
    {
      stage: "bronze",
      attempt: 1,
      status: "queued",
      queued_at: "2026-01-15T11:40:00Z",
      waits: [
        {
          kind: "connection",
          started_at: "2026-01-15T11:40:00Z",
          holder_started_at: running.started_at,
        },
      ],
    },
  ],
};

const PLACEMENT_REASON =
  "0/1 nodes are available: 1 Insufficient memory. no new claims to deallocate, preemption: 0/1 nodes are available: 1 No preemption victims found for incoming pod.";

export const withdrawn: ConnectorRun = {
  sync_id: "withdrawn",
  status: "succeeded",
  started_at: "2026-01-15T07:00:00Z",
  finished_at: "2026-01-15T09:47:56Z",
  duration_ms: 3_062_000,
  stages: [
    {
      stage: "bronze",
      attempt: 1,
      status: "succeeded",
      airbyte_job_id: "28",
      queued_at: "2026-01-15T07:00:00Z",
      started_at: "2026-01-15T08:56:54Z",
      finished_at: "2026-01-15T09:40:22Z",
      waits: Array.from({ length: 8 }, (_, index) => ({
        kind: "placement" as const,
        withdrawn_job: String(20 + index),
        reason: PLACEMENT_REASON,
        started_at: `2026-01-15T07:${10 + index * 5}:00Z`,
        ended_at: `2026-01-15T07:${14 + index * 5}:00Z`,
      })),
    },
    {
      stage: "transform-staging",
      attempt: 1,
      status: "succeeded",
      started_at: "2026-01-15T09:40:54Z",
      finished_at: "2026-01-15T09:44:21Z",
    },
    {
      stage: "identity-seed",
      attempt: 1,
      status: "succeeded",
      started_at: "2026-01-15T09:44:37Z",
      finished_at: "2026-01-15T09:44:45Z",
    },
  ],
};
