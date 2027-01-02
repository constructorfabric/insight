import { useTranslation } from "react-i18next";
import { useEffect, useRef, useState } from "react";

import type {
  ConnectorHealth,
  ScheduleRead,
} from "@/api/connector-health-client";
import { ConnectorsApiError } from "@/api/connectors-client";
import { Alert, Button, toast } from "@gears-frontx/ui-kit";
import { ConnectorScheduleHeader } from "./connector-schedule-header";
import { ConnectorScheduleStatus } from "./connector-schedule-status";
import { ConnectorScheduleEditor } from "./connector-schedule-editor";
import { saveError } from "./connector-schedule-editor/save-error";
import { scheduleTransitionMessage } from "@/lib/portal/connector-schedule-display";
import { scheduleClockPhrase } from "@/lib/portal/connector-schedule-time";
import {
  instanceKey,
  settingsBlockSync,
  syncsOnSchedule,
} from "@/lib/portal/connector-health";
import { isScheduleOverride } from "@/lib/portal/connector-schedule";
import {
  useConnectorSchedule,
  useWriteConnectorSchedule,
} from "@/queries/connector-health";
import { useConnectorScheduleAuthor } from "@/queries/connector-schedule-author";

export function ConnectorSchedulePane({
  row,
  polling,
  reconcileIntervalSecs,
}: {
  row: ConnectorHealth;
  polling: boolean;
  reconcileIntervalSecs?: number | null;
}) {
  const { t } = useTranslation();
  const query = useConnectorSchedule(row, polling);
  const write = useWriteConnectorSchedule(row);
  const [failedRevision, setFailedRevision] = useState<number>();
  const [retryError, setRetryError] = useState<{
    message: string;
    read: ScheduleRead;
  } | null>(null);
  const retrying = useRef(false);
  const runsControl = useRef<HTMLButtonElement>(null);
  const [focusRequest, setFocusRequest] = useState(0);
  const focusedRequest = useRef(0);
  const observed = query.data?.schedule;
  const schedule = row.source_id == null ? undefined : observed;
  const visibleRetryError =
    retryError &&
    schedule?.status === "pending" &&
    retryError.read.schedule.connector === schedule.connector &&
    retryError.read.schedule.source_id === schedule.source_id &&
    retryError.read.schedule.pending_reason === schedule.pending_reason &&
    retryError.read.schedule.revision === schedule.revision &&
    retryError.read.schedule.requested?.updated_at ===
      schedule.requested?.updated_at
      ? retryError
      : null;
  if (retryError && !visibleRetryError) setRetryError(null);
  const identity = instanceKey(row);
  const [seen, setSeen] = useState({
    identity,
    status: observed?.status,
    revision: observed?.revision,
    message: "",
  });
  if (
    identity !== seen.identity ||
    observed?.status !== seen.status ||
    observed?.revision !== seen.revision
  ) {
    const message =
      identity === seen.identity &&
      seen.status !== undefined &&
      seen.revision !== undefined &&
      observed &&
      observed.revision >= seen.revision &&
      observed.revision !== failedRevision
        ? scheduleTransitionMessage(
            observed,
            syncsOnSchedule(row, observed.live)
          )
        : "";
    setSeen({
      identity,
      status: observed?.status,
      revision: observed?.revision,
      message,
    });
  }

  useEffect(() => {
    if (seen.message)
      toast.add({
        type: "success",
        title: seen.message,
      });
  }, [seen]);

  useEffect(() => {
    if (write.isPending || focusRequest === focusedRequest.current) return;
    runsControl.current?.focus({ preventScroll: true });
    focusedRequest.current = focusRequest;
  }, [focusRequest, write.isPending]);

  const focusRuns = () => setFocusRequest((request) => request + 1);

  async function reload(): Promise<ScheduleRead> {
    const result = await query.refetch();
    if (result.error || !result.data)
      throw (
        result.error ?? new Error(t("connectors.schedule.unavailable_error"))
      );
    return result.data;
  }

  async function save(etag: string, crons: string[] | null) {
    try {
      const result = await write.mutateAsync({ etag, crons });
      setFailedRevision(undefined);
      return result;
    } catch (error) {
      setFailedRevision(schedule?.revision);
      throw error;
    }
  }

  async function saveAgain() {
    const read = query.data;
    const request = read?.schedule.requested;
    if (!read || !request || write.isPending || retrying.current) return;
    retrying.current = true;
    setRetryError(null);
    setFailedRevision(undefined);
    try {
      await write.mutateAsync({
        etag: read.etag,
        crons: isScheduleOverride(request) ? request.crons : null,
      });
      focusRuns();
    } catch (error) {
      if (error instanceof ConnectorsApiError && error.status === 412) {
        const { data, error: reloadError } = await query.refetch();
        if (reloadError || !data) return;
        setRetryError({
          read: data,
          message: t("connectors.schedule.overdue_conflict"),
        });
      } else {
        setRetryError({
          read,
          message: saveError(error, read.schedule.next_reconcile_at),
        });
      }
    } finally {
      retrying.current = false;
    }
  }

  const request = schedule?.requested;
  const paused = row.status?.state === "paused" ? row.status : null;
  const blocked = settingsBlockSync(row);
  const pausePending = schedule?.suspension?.pending === true;
  const person = useConnectorScheduleAuthor(request?.updated_by);

  return (
    <div
      data-slot="connector-schedule-pane"
      className="min-w-0 space-y-2 [overflow-wrap:anywhere] whitespace-normal"
    >
      <div aria-live="polite" className="sr-only">
        <span key={`${seen.identity}/${seen.revision}/${seen.status}`}>
          {seen.message}
        </span>
      </div>
      <ConnectorScheduleHeader
        schedule={schedule}
        status={row.status}
        loading={query.isPending && !schedule && row.source_id != null}
      />
      {(paused || pausePending) && (
        <div
          className="space-y-1 text-sm text-muted-foreground"
          aria-live="polite"
        >
          {paused && <p>{t(`connectors.status.cause.${paused.cause}`)}</p>}
          {pausePending && <p>{t("connectors.schedule.pause_pending")}</p>}
        </div>
      )}
      {isScheduleOverride(request) && (
        <p className="text-xs text-muted-foreground">
          {t("connectors.schedule.request_author", {
            person,
            time: scheduleClockPhrase(request.updated_at),
          })}
        </p>
      )}
      {schedule && query.data && (
        <ConnectorScheduleEditor
          read={query.data}
          saving={write.isPending}
          syncs={syncsOnSchedule(row, schedule.live)}
          runsControl={runsControl}
          save={save}
          reload={reload}
          onSettled={focusRuns}
        />
      )}
      {schedule && (schedule.read_error || !blocked) && (
        <ConnectorScheduleStatus
          schedule={schedule}
          status={row.status}
          reconcileIntervalSecs={reconcileIntervalSecs}
          onSaveAgain={() => void saveAgain()}
          saving={write.isPending}
        />
      )}
      {visibleRetryError && (
        <Alert role="alert" variant="destructive">
          {visibleRetryError.message}
        </Alert>
      )}
      {query.isPending && row.source_id != null && (
        <p className="text-sm text-muted-foreground">
          {t("connectors.schedule.loading")}
        </p>
      )}
      {query.isError && (
        <div className="text-sm text-destructive">
          {t("connectors.schedule.load_error")}{" "}
          <Button variant="link" size="sm" onClick={() => void query.refetch()}>
            {t("common.actions.retry")}
          </Button>
        </div>
      )}
    </div>
  );
}
