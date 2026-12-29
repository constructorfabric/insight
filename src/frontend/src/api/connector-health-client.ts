import i18n from "@/i18n";

import { CONNECTORS_BASE, ConnectorsApiError } from "@/api/connectors-client";
import { fetchWithAuth } from "@/api/fetch-with-auth";

export type SyncStatus =
  | "pending"
  | "running"
  | "incomplete"
  | "succeeded"
  | "failed"
  | "cancelled"
  | "unknown";

export interface SyncFact {
  job_id: string;
  status: string;
  started_at?: string | null;
  duration_ms?: number | null;
  records_reported?: number | null;
}

type ConnectorRunWait = {
  started_at: string;
  ended_at?: string | null;
} & (
  | {
      kind: "lock";
      holder?: string | null;
    }
  | {
      kind: "connection";
      holder_started_at?: string | null;
    }
  | {
      kind: "placement";
      blocked_by_sync?: boolean;
      reason?: string | null;
      withdrawn_job?: string | null;
      episode_started_at?: string | null;
    }
);

export interface ConnectorRunStage {
  waits?: ConnectorRunWait[];
  stage: string;
  attempt: number;
  airbyte_job_id?: string | null;
  status: string;
  queued_at?: string | null;
  started_at?: string | null;
  finished_at?: string | null;
  duration_ms?: number | null;
  reason?: string | null;
}

export interface ConnectorRun {
  sync_id: string;
  execution_started_at?: string;
  status: string;
  started_at: string;
  finished_at?: string | null;
  duration_ms?: number | null;
  wait_ms?: number | null;
  load_ms?: number | null;
  transform_ms?: number | null;
  records_reported?: number | null;
  stages: ConnectorRunStage[];
}

export interface ConnectorInstance {
  tenant_id?: string | null;
  source_id?: string | null;
}

export type ScheduleOrigin = "api" | "annotation" | "descriptor" | "default";

export interface InheritedSchedule {
  crons: string[];
  origin: ScheduleOrigin;
}

export interface AppliedSchedule {
  crons: string[];
  suspended: boolean;
  timezone?: string | null;
  origin?: ScheduleOrigin | null;
}

export interface LiveSchedule extends AppliedSchedule {
  observed_at: string;
  suspension_etag?: string | null;
}

export interface ConnectorHealth extends ConnectorInstance {
  connector: string;
  title: string;
  display_name?: string | null;
  read_only?: boolean | null;
  included_with?: string | null;
  configured: boolean;
  condition?: ConnectorCondition | null;
  schedule?: AppliedSchedule | null;
  schedule_request?: ScheduleRequestState | null;
  last_sync?: SyncFact | null;
  latest_run?: ConnectorRun | null;
  last_successful_run?: ConnectorRun | null;
  actions?: ConnectorAction[] | null;
}

export type SchedulePendingReason =
  "no_cronworkflow" | "awaiting_reconcile" | "different_schedule";

export type ScheduleStatus = "inherited" | "pending" | "applied" | "paused";

export interface RequestedSchedule {
  crons: string[];
  updated_at: string;
  updated_by: string;
}

export interface ScheduleRequestState {
  read_error?: string | null;
  crons: string[];
  revision: number;
  last_observation?: {
    status: ScheduleStatus;
    observed_at: string;
  } | null;
}

export interface ConnectorResources {
  airbyte_cpu_millis?: number;
  airbyte_memory_bytes?: number;
  dbt_cpu_millis?: number;
  dbt_memory_bytes?: number;
  identity_cpu_millis?: number;
  identity_memory_bytes?: number;
  dbt_query_memory_bytes?: number;
}

export interface ConnectorResourceState {
  requested: ConnectorResources;
  live: ConnectorResources | null;
  inherited: ConnectorResources | null;
  status: ScheduleStatus | null;
  read_error: string | null;
}

export interface ScheduleSuspension {
  manual: boolean;
  etag: string;
  pending: boolean;
}

export type PauseCause = "operator" | "upgrade" | "admin";

export type ConnectorAction = "sync_now" | "pause" | "resume";

export type ConnectorConnection =
  | { state: "confirmed" }
  | { state: "checking" }
  | { state: "failed"; reason: string; part?: string | null };

export interface ConnectorCondition {
  connection: ConnectorConnection;
  pause?: PauseCause | null;
}

export interface ConnectorSchedule {
  resources?: ConnectorResourceState;
  suspension?: ScheduleSuspension | null;
  connector: string;
  source_id: string;
  revision: number;
  requested?: RequestedSchedule | null;
  live?: LiveSchedule | null;
  inherited?: InheritedSchedule | null;
  status: ScheduleStatus | null;
  actions?: ConnectorAction[] | null;
  read_error?: string | null;
  pending_reason?: SchedulePendingReason | null;
  next_reconcile_at?: string | null;
  reconcile_interval_secs?: number | null;
}

export interface ScheduleRead {
  schedule: ConnectorSchedule;
  etag: string;
}

async function scheduleRequest(
  instance: ConnectorInstanceRef,
  method: "GET" | "PUT" | "DELETE",
  etag?: string,
  body?: { crons: string[] } | { suspended: boolean }
): Promise<ScheduleRead> {
  const headers: Record<string, string> = {};
  if (etag !== undefined) headers["If-Match"] = etag;
  if (method === "PUT") headers["Content-Type"] = "application/json";
  const action = body && "suspended" in body ? "/suspension" : "";
  const res = await fetchWithAuth(
    `${CONNECTORS_BASE}/connectors/${encodeURIComponent(instance.connector)}/${encodeURIComponent(instance.source_id ?? "")}/schedule${action}`,
    {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
    }
  );
  if (!res.ok)
    throw new ConnectorsApiError(
      res.status,
      await res.json().catch(() => null)
    );
  const schedule = (await res.json()) as ConnectorSchedule;
  const revision = res.headers.get("ETag");
  if (revision === null)
    throw new Error(i18n.t("connectors.schedule.missing_revision"));
  return { schedule, etag: revision };
}

export const getConnectorSchedule = (instance: ConnectorInstanceRef) =>
  scheduleRequest(instance, "GET");
export const putConnectorSchedule = (
  instance: ConnectorInstanceRef,
  etag: string,
  crons: string[]
) => scheduleRequest(instance, "PUT", etag, { crons });
export const putConnectorScheduleSuspension = (
  instance: ConnectorInstanceRef,
  etag: string,
  suspended: boolean
) => scheduleRequest(instance, "PUT", etag, { suspended });
export const deleteConnectorSchedule = (
  instance: ConnectorInstanceRef,
  etag: string
) => scheduleRequest(instance, "DELETE", etag);

export interface ConnectorInstanceRef extends ConnectorInstance {
  connector: string;
}

export type ConnectorSyncAction =
  | { kind: "start"; requestId: string }
  | { kind: "cancel"; runId: string; executionStartedAt: string };

export async function requestConnectorSync(
  instance: ConnectorInstanceRef,
  action: ConnectorSyncAction
): Promise<{ sync_id: string }> {
  const connector = encodeURIComponent(instance.connector);
  const source = encodeURIComponent(instance.source_id ?? "");
  const path = `${CONNECTORS_BASE}/connectors/${connector}/${source}/syncs`;
  const url =
    action.kind === "cancel"
      ? `${path}/${encodeURIComponent(action.runId)}/cancel`
      : path;
  const res = await fetchWithAuth(url, {
    method: "POST",
    ...(action.kind === "start"
      ? { headers: { "Idempotency-Key": action.requestId } }
      : {
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            execution_started_at: action.executionStartedAt,
          }),
        }),
  });
  if (!res.ok) {
    throw new ConnectorsApiError(
      res.status,
      await res.json().catch(() => null)
    );
  }
  return (await res.json()) as { sync_id: string };
}

export interface ConnectorHealthSummary {
  sync_actions_available?: boolean;
  schedule_read_error?: string | null;
  history_read_error?: string | null;
  as_of: string;
  checked_at?: string | null;
  typical_read_interval_ms?: number | null;
  history_available: boolean;
  connectors: ConnectorHealth[];
}

export interface ConnectorSyncHistory extends ConnectorInstance {
  connector: string;
  syncs: SyncFact[];
  runs?: ConnectorRun[];
  history_read_error?: string | null;
  window: number;
}

export async function getConnectorHealth(): Promise<ConnectorHealthSummary> {
  const res = await fetchWithAuth(`${CONNECTORS_BASE}/connector-health`);
  if (!res.ok) {
    throw new ConnectorsApiError(
      res.status,
      await res.json().catch(() => null)
    );
  }
  return (await res.json()) as ConnectorHealthSummary;
}

export async function getConnectorSyncs(
  instance: ConnectorInstanceRef
): Promise<ConnectorSyncHistory> {
  const scope = new URLSearchParams();
  if (instance.source_id != null) {
    scope.set("source_id", instance.source_id);
  }
  const query = scope.toString();
  const res = await fetchWithAuth(
    `${CONNECTORS_BASE}/connector-health/${encodeURIComponent(instance.connector)}/syncs` +
      (query === "" ? "" : `?${query}`)
  );
  if (!res.ok) {
    throw new ConnectorsApiError(
      res.status,
      await res.json().catch(() => null)
    );
  }
  return (await res.json()) as ConnectorSyncHistory;
}
