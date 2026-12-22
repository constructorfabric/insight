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
          kind: "lock",
          started_at: "2026-01-15T11:40:00Z",
          holder: running.started_at,
        },
      ],
    },
  ],
};
