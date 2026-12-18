import {
  useIsMutating,
  useMutation,
  useQuery,
  useQueryClient,
  type UseQueryResult,
} from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";

import {
  getConnectorHealth,
  getConnectorSyncs,
  requestConnectorSync,
  type ConnectorSyncAction,
  getConnectorSchedule,
  putConnectorSchedule,
  putConnectorScheduleSuspension,
  deleteConnectorSchedule,
  type ScheduleRead,
  type ScheduleStatus,
  type ConnectorHealthSummary,
  type ConnectorHealth,
  type ConnectorInstanceRef,
  type ConnectorSyncHistory,
} from "@/api/connector-health-client";
import { ConnectorsApiError, isScheduleBusy } from "@/api/connectors-client";
import { sessionAuthorizationScope } from "@/auth/session-scope";
import { useAuth } from "@/auth/use-auth";
import { instanceKey } from "@/lib/portal/connector-health";
import { isActiveRun } from "@/lib/portal/connector-runs";
import { INSTANCES_KEY } from "@/queries/connector-instances";

const KEY = ["connector-health"] as const;

const RECHECK_MS = 60_000;
const PENDING_POLL_MS = 30_000;
const ACTIVE_RUN_POLL_MS = 3_000;

export function useConnectorHealth(): UseQueryResult<ConnectorHealthSummary> {
  const { session } = useAuth();
  const client = useQueryClient();
  const scope = sessionAuthorizationScope(session);
  return useQuery({
    queryKey: [...KEY, "summary", sessionAuthorizationScope(session)],
    queryFn: async () => {
      const summary = await getConnectorHealth();
      return {
        ...summary,
        connectors: summary.connectors.map((row) => {
          if (summary.schedule_read_error) return row;
          const read = client.getQueryData<ScheduleRead>([
            ...KEY,
            "schedule",
            instanceKey(row),
            scope,
          ]);
          const schedule = read?.schedule;
          if (!schedule?.live) return row;
          const suspensionDiffers =
            schedule.live.suspended !== row.schedule?.suspended;
          if (
            schedule.status !== "applied" &&
            schedule.status !== "inherited" &&
            schedule.status !== "paused" &&
            !suspensionDiffers
          )
            return row;
          if (schedule.revision < (row.schedule_request?.revision ?? 0))
            return row;
          if (
            compareScheduleObservations(
              schedule.live.observed_at,
              row.schedule_request?.last_observation?.observed_at ??
                summary.as_of
            ) <= 0
          )
            return row;
          return {
            ...row,
            schedule: schedule.live,
            schedule_request:
              (suspensionDiffers ||
                schedule.revision > (row.schedule_request?.revision ?? 0)) &&
              schedule.status
                ? {
                    revision: schedule.revision,
                    crons: schedule.requested?.crons ?? [],
                    last_observation: {
                      status: schedule.status,
                      observed_at: schedule.live.observed_at,
                    },
                  }
                : row.schedule_request,
          };
        }),
      };
    },
    staleTime: 0,
    refetchOnMount: "always",
    refetchInterval: (query) => {
      const rows = query.state.data?.connectors;
      if (query.state.data?.sync_actions_available && rows?.some((row) => row.latest_run && isActiveRun(row.latest_run)))
        return ACTIVE_RUN_POLL_MS;
      return rows?.some((row) => scheduleNeedsPolling(row.schedule_request?.last_observation?.status))
        ? PENDING_POLL_MS
        : RECHECK_MS;
    },
  });
}

export function scheduleNeedsPolling(
  status: ScheduleStatus | null | undefined
): boolean {
  return status === "pending";
}

export function useConnectorSchedule(
  instance: ConnectorInstanceRef & Pick<ConnectorHealth, "schedule_request">,
  polling: boolean
): UseQueryResult<ScheduleRead> {
  const { session } = useAuth();
  const query = useQuery({
    queryKey: [
      ...KEY,
      "schedule",
      instanceKey(instance),
      sessionAuthorizationScope(session),
    ],
    queryFn: () => getConnectorSchedule(instance),
    enabled: instance.source_id != null,
    staleTime: 0,
    refetchOnMount: "always",
    refetchInterval: (query) => schedulePollInterval(query.state.data, polling),
  });
  const checked = useRef("");
  const hint = instance.schedule_request;
  const identity = `${instanceKey(instance)}/${sessionAuthorizationScope(session)}`;
  const revision = hint?.revision;
  const observedAt = hint?.last_observation?.observed_at;
  const { data, isFetching, refetch } = query;
  useEffect(() => {
    if (!data || isFetching || revision === undefined) return;
    const newer =
      revision > data.schedule.revision ||
      (revision === data.schedule.revision &&
        observedAt !== undefined &&
        (!data.schedule.live ||
          compareScheduleObservations(
            observedAt,
            data.schedule.live.observed_at
          ) > 0));
    const stamp = `${identity}/${revision}/${observedAt}`;
    if (newer && checked.current !== stamp) {
      checked.current = stamp;
      void refetch();
    }
  }, [identity, revision, observedAt, data, isFetching, refetch]);
  return query;
}

export function useWriteConnectorSchedule(instance: ConnectorInstanceRef) {
  const client = useQueryClient();
  const { session } = useAuth();
  const scheduleKey = [...KEY, "schedule", instanceKey(instance)];
  const summaryKey = [...KEY, "summary"];
  const scope = sessionAuthorizationScope(session);
  return useMutation({
    mutationFn: (change: { etag: string; crons: string[] | null }) =>
      change.crons === null
        ? deleteConnectorSchedule(instance, change.etag)
        : putConnectorSchedule(instance, change.etag, change.crons),
    onSuccess: async (read) => {
      const cached = client.getQueryData<ScheduleRead>([...scheduleKey, scope]);
      if (latestScheduleRead(cached, read) === read) {
        client.setQueryData([...scheduleKey, scope], read);
        client.setQueryData<ConnectorHealthSummary>(
          [...summaryKey, scope],
          (summary) => updateSummary(summary, instance, read)
        );
      }
      await Promise.all([
        client.invalidateQueries({ queryKey: summaryKey }),
        client.invalidateQueries({ queryKey: scheduleKey }),
      ]);
    },
  });
}

export function useConnectorScheduleSuspension(instance: ConnectorInstanceRef) {
  const client = useQueryClient();
  const { session } = useAuth();
  const scope = sessionAuthorizationScope(session);
  const key = instanceKey(instance);
  const scheduleKey = [...KEY, "schedule", key, scope];
  const summaryKey = [...KEY, "summary", scope];
  const mutationKey = [...KEY, "suspension", key, scope];
  const pending = useIsMutating({ mutationKey, exact: true });
  const mutation = useMutation({
    mutationKey,
    mutationFn: async ({
      etag,
      suspended,
    }: {
      etag: string;
      suspended: boolean;
    }) => {
      const result = await putConnectorScheduleSuspension(
        instance,
        etag,
        suspended
      ).then(
        (read) => ({ ok: true, read }) as const,
        (error: unknown) => ({ ok: false, error }) as const
      );
      const refused = !result.ok && isSuspensionRefusal(result.error);
      try {
        let confirmed: ScheduleRead;
        try {
          confirmed =
            result.ok && result.read.schedule.suspension
              ? result.read
              : await getConnectorSchedule(instance);
        } catch (error) {
          const before =
            client.getQueryState(scheduleKey)?.dataUpdateCount ?? 0;
          await client.refetchQueries({ queryKey: scheduleKey, exact: true });
          const retry = client.getQueryState<ScheduleRead>(scheduleKey);
          if (
            retry?.status !== "success" ||
            !retry.data ||
            retry.dataUpdateCount <= before
          ) {
            if (refused) throw result.error;
            throw new Error("Could not read back schedule suspension", {
              cause: error,
            });
          }
          confirmed = retry.data;
        }
        await Promise.all([
          client.cancelQueries({ queryKey: scheduleKey, exact: true }),
          client.cancelQueries({ queryKey: summaryKey, exact: true }),
        ]);
        const read = latestScheduleRead(
          client.getQueryData<ScheduleRead>(scheduleKey),
          confirmed
        );
        client.setQueryData(scheduleKey, read);
        client.setQueryData<ConnectorHealthSummary>(summaryKey, (summary) =>
          updateSummary(summary, instance, read, true)
        );
        if (
          !result.ok &&
          (refused ||
            (read.schedule.suspension?.manual ??
              read.schedule.live?.suspended) !== suspended)
        )
          throw result.error;
        if (!read.schedule.live && !read.schedule.suspension?.pending)
          throw new Error("Live schedule unavailable");
      } finally {
        await client.invalidateQueries({ queryKey: summaryKey, exact: true });
      }
    },
  });
  return {
    ...mutation,
    isPending: pending > 0,
    isRefused: isSuspensionRefusal(mutation.error),
  };
}

export function useConnectorPause(instance: ConnectorInstanceRef) {
  const client = useQueryClient();
  const { session } = useAuth();
  const scope = sessionAuthorizationScope(session);
  const suspension = useConnectorScheduleSuspension(instance);
  return useMutation({
    mutationFn: async (suspended: boolean) => {
      const read = await client.fetchQuery({
        queryKey: [...KEY, "schedule", instanceKey(instance), scope],
        queryFn: () => getConnectorSchedule(instance),
        staleTime: 0,
      });
      const etag =
        read.schedule.suspension?.etag ?? read.schedule.live?.suspension_etag;
      if (!etag) throw new Error("The schedule serves no pause revision.");
      await suspension.mutateAsync({ etag, suspended });
    },
    onSettled: () => client.invalidateQueries({ queryKey: INSTANCES_KEY }),
  });
}

function isSuspensionRefusal(error: unknown): boolean {
  return (
    isScheduleBusy(error) ||
    (error instanceof ConnectorsApiError &&
      error.status >= 400 &&
      error.status < 500 &&
      error.status !== 408)
  );
}

function compareScheduleObservations(left: string, right: string): number {
  const difference = Date.parse(left) - Date.parse(right);
  if (difference !== 0) return difference;
  const fraction = (time: string) =>
    Number((time.match(/\.(\d+)/)?.[1] ?? "").padEnd(9, "0"));
  return fraction(left) - fraction(right);
}

function latestScheduleRead(
  cached: ScheduleRead | undefined,
  incoming: ScheduleRead
): ScheduleRead {
  if (!cached) return incoming;
  const previous = cached.schedule;
  const next = incoming.schedule;
  if (previous.revision !== next.revision)
    return previous.revision > next.revision ? cached : incoming;
  if (
    previous.live &&
    next.live &&
    compareScheduleObservations(
      previous.live.observed_at,
      next.live.observed_at
    ) > 0
  )
    return cached;
  return incoming;
}

function updateSummary(
  summary: ConnectorHealthSummary | undefined,
  instance: ConnectorInstanceRef,
  read: ScheduleRead,
  refreshLive = false
): ConnectorHealthSummary | undefined {
  const { live, requested, revision, status, read_error } = read.schedule;
  return (
    summary && {
      ...summary,
      connectors: summary.connectors.map((row) =>
        instanceKey(row) === instanceKey(instance)
          ? {
              ...row,
              schedule: refreshLive
                ? (live ?? null)
                : (status === "applied" || status === "inherited") && live
                  ? live
                  : row.schedule,
              schedule_request: {
                revision,
                crons: requested?.crons ?? [],
                last_observation:
                  live && status
                    ? { status, observed_at: live.observed_at }
                    : null,
                ...(read_error ? { read_error } : {}),
              },
            }
          : row
      ),
    }
  );
}

export function schedulePollInterval(
  read: ScheduleRead | undefined,
  polling: boolean
): number | false {
  return polling ||
    read?.schedule.suspension?.pending ||
    scheduleNeedsPolling(read?.schedule.status)
    ? PENDING_POLL_MS
    : false;
}

export function useConnectorSyncs(
  instance: ConnectorInstanceRef | null
): UseQueryResult<ConnectorSyncHistory> {
  const { session } = useAuth();
  return useQuery({
    queryKey: [
      ...KEY,
      "syncs",
      instance === null ? null : instanceKey(instance),
      sessionAuthorizationScope(session),
    ],
    queryFn: () => getConnectorSyncs(instance as ConnectorInstanceRef),
    enabled: instance !== null,
    staleTime: 0,
    refetchInterval: (query) =>
      query.state.data?.runs?.some(isActiveRun)
        ? ACTIVE_RUN_POLL_MS
        : RECHECK_MS,
  });
}

export function useConnectorSyncAction(
  instance: ConnectorInstanceRef,
  observedRunId?: string
) {
  const { session } = useAuth();
  const client = useQueryClient();
  const scope = sessionAuthorizationScope(session);
  const [unobservedId, setUnobservedId] = useState<string>();
  const mutation = useMutation({
    mutationFn: (action: ConnectorSyncAction) => requestConnectorSync(instance, action),
    onSettled: async () => {
      await Promise.all([
        client.invalidateQueries({ queryKey: [...KEY, "summary", scope] }),
        client.invalidateQueries({ queryKey: [...KEY, "syncs", instanceKey(instance), scope] }),
      ]);
    },
  });

  const acceptedId = mutation.variables?.kind === "start" ? mutation.data?.sync_id : undefined;
  const { reset } = mutation;
  const awaitingObservation = acceptedId !== undefined &&
    acceptedId !== observedRunId && acceptedId !== unobservedId;
  useEffect(() => {
    if (acceptedId !== undefined && acceptedId === observedRunId) reset();
  }, [acceptedId, observedRunId, reset]);
  useEffect(() => {
    if (!awaitingObservation) return;
    const poll = setInterval(() => {
      void client.invalidateQueries({ queryKey: [...KEY, "summary", scope] });
    }, ACTIVE_RUN_POLL_MS);
    const stop = setTimeout(() => setUnobservedId(acceptedId), 30_000);
    return () => {
      clearInterval(poll);
      clearTimeout(stop);
    };
  }, [acceptedId, awaitingObservation, client, scope]);

  return { ...mutation, awaitingObservation };
}
