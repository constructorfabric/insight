import {
  Button,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@gears-frontx/ui-kit";
import { CircleStop, Pencil, RefreshCw } from "lucide-react";
import { useRef, useState, type ReactElement, type RefObject } from "react";
import { useTranslation } from "react-i18next";

import type {
  ConnectorHealth,
  ConnectorRun,
  ConnectorSyncAction as SyncAction,
} from "@/api/connector-health-client";
import { ConfirmDialog } from "@/components/confirm-dialog";
import { isEditable, rowId, rowLabel } from "@/lib/portal/connector-rows";
import { isActiveRun } from "@/lib/portal/connector-runs";
import { cn } from "@/lib/utils";
import { useConnectorSyncAction } from "@/queries/connector-health";

function blockedReason({ actions, condition }: ConnectorHealth) {
  if (actions?.includes("sync_now")) return null;
  if (condition?.connection.state === "checking")
    return "connectors.actions.checking" as const;
  if (condition?.connection.state === "confirmed" && condition.pause)
    return "connectors.actions.resume_to_start" as const;
  return "connectors.actions.unavailable" as const;
}

export function ConnectorSyncAction({
  row,
  run,
  onEdit,
}: {
  row: ConnectorHealth;
  run?: ConnectorRun | null;
  onEdit: () => void;
}) {
  const { t } = useTranslation();
  const mutation = useConnectorSyncAction(row, run?.sync_id);
  const [approval, setApproval] = useState<SyncAction | null>(null);
  const [asking, setAsking] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const activeRun = run && isActiveRun(run) ? run : null;
  const waiting =
    mutation.isPending ||
    mutation.awaitingObservation ||
    activeRun?.status === "cancelling";
  const reason = activeRun ? null : blockedReason(row);
  const edits =
    !activeRun &&
    isEditable(row) &&
    row.condition?.connection.state === "failed";

  if (!row.source_id || (!row.actions && !activeRun && !edits)) return null;

  const cancel = approval?.kind === "cancel";
  const approvalStale =
    asking &&
    (approval?.kind === "cancel"
      ? activeRun?.sync_id !== approval.runId ||
        (activeRun.execution_started_at ?? activeRun.started_at) !==
          approval.executionStartedAt
      : activeRun !== null || reason !== null);

  function ask() {
    mutation.reset();
    setAsking(true);
    setApproval(
      activeRun
        ? {
            kind: "cancel",
            runId: activeRun.sync_id,
            executionStartedAt:
              activeRun.execution_started_at ?? activeRun.started_at,
          }
        : { kind: "start", requestId: crypto.randomUUID() }
    );
  }

  return (
    <>
      {edits ? (
        <ActionButton
          label={t("common.actions.edit")}
          icon={<Pencil />}
          onClick={onEdit}
        />
      ) : (
        <ActionButton
          buttonRef={button}
          label={t(
            mutation.awaitingObservation
              ? "connectors.actions.starting"
              : activeRun
                ? "connectors.actions.cancel"
                : "connectors.actions.start"
          )}
          icon={activeRun ? <CircleStop /> : <RefreshCw />}
          className={cn(activeRun && !waiting && "text-destructive")}
          waiting={waiting}
          reason={reason && t(reason)}
          onClick={ask}
        />
      )}
      <ConfirmDialog
        open={asking}
        onOpenChange={setAsking}
        finalFocus={() =>
          button.current?.disabled === false
            ? button.current
            : document.getElementById(rowId(row))
        }
        title={t(
          cancel
            ? "connectors.actions.confirm_cancel"
            : "connectors.actions.confirm_start"
        )}
        description={t(
          cancel
            ? "connectors.actions.cancel_description"
            : "connectors.actions.start_description",
          { name: rowLabel(row) }
        )}
        confirmLabel={t(
          cancel ? "connectors.actions.cancel" : "connectors.actions.start"
        )}
        cancelLabel={cancel ? t("connectors.actions.keep") : undefined}
        destructive={cancel}
        isPending={mutation.isPending}
        confirmDisabled={approvalStale || waiting}
        error={
          mutation.isError
            ? t(
                cancel
                  ? "connectors.actions.cancel_failed"
                  : "connectors.actions.start_failed"
              )
            : approvalStale
              ? t("connectors.actions.changed")
              : null
        }
        onConfirm={() => {
          if (approval && !approvalStale && !waiting)
            mutation.mutate(approval, { onSuccess: () => setAsking(false) });
        }}
      />
    </>
  );
}

function ActionButton({
  buttonRef,
  label,
  icon,
  className,
  waiting = false,
  reason = null,
  onClick,
}: {
  buttonRef?: RefObject<HTMLButtonElement | null>;
  label: string;
  icon: ReactElement;
  className?: string;
  waiting?: boolean;
  reason?: string | null;
  onClick: () => void;
}) {
  const button = (
    <Button
      ref={buttonRef}
      type="button"
      size="sm"
      variant="outline"
      icon={icon}
      aria-label={label}
      className={className}
      loading={waiting}
      disabled={reason !== null}
      onClick={onClick}
    />
  );

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          reason !== null ? (
            <span tabIndex={0} className="inline-flex">
              {button}
            </span>
          ) : (
            button
          )
        }
      />
      <TooltipContent>{reason ?? label}</TooltipContent>
    </Tooltip>
  );
}
