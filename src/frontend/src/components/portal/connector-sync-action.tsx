import {
  Button,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@gears-frontx/ui-kit";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import type {
  ConnectorHealth,
  ConnectorRun,
  ConnectorSyncAction as SyncAction,
} from "@/api/connector-health-client";
import { ConfirmDialog } from "@/components/confirm-dialog";
import { isActiveRun } from "@/lib/portal/connector-runs";
import { cn } from "@/lib/utils";
import { useConnectorSyncAction } from "@/queries/connector-health";

export function ConnectorSyncAction({
  row,
  run,
}: {
  row: ConnectorHealth;
  run?: ConnectorRun | null;
}) {
  const { t } = useTranslation();
  const mutation = useConnectorSyncAction(row, run?.sync_id);
  const [approval, setApproval] = useState<SyncAction | null>(null);
  const activeRun = run && isActiveRun(run) ? run : null;
  const waiting =
    mutation.isPending ||
    mutation.awaitingObservation ||
    activeRun?.status === "cancelling";
  const reason =
    activeRun || row.actions?.includes("sync_now")
      ? null
      : row.status?.state === "paused"
        ? t("connectors.actions.resume_to_start")
        : t("connectors.actions.unavailable");

  if (!row.source_id || (!row.actions && !activeRun)) return null;

  const label = t(
    mutation.awaitingObservation
      ? "connectors.actions.starting"
      : activeRun
        ? "connectors.actions.cancel"
        : "connectors.actions.start"
  );
  const cancel = approval?.kind === "cancel";
  const approvalStale =
    approval?.kind === "cancel"
      ? activeRun?.sync_id !== approval.runId ||
        (activeRun.execution_started_at ?? activeRun.started_at) !==
          approval.executionStartedAt
      : activeRun !== null || reason !== null;

  const button = (
    <Button
      type="button"
      size="sm"
      variant="outline"
      className={cn("w-24", activeRun && !waiting && "text-destructive")}
      aria-busy={waiting}
      disabled={waiting || reason !== null}
      onClick={() => {
        mutation.reset();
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
      }}
    >
      {label}
    </Button>
  );

  return (
    <>
      {reason ? (
        <Tooltip>
          <TooltipTrigger
            render={<span tabIndex={0} className="inline-flex" />}
          >
            {button}
          </TooltipTrigger>
          <TooltipContent>{reason}</TooltipContent>
        </Tooltip>
      ) : (
        button
      )}
      <ConfirmDialog
        open={approval !== null}
        onOpenChange={(open) => {
          if (!open) setApproval(null);
        }}
        title={t(
          cancel
            ? "connectors.actions.confirm_cancel"
            : "connectors.actions.confirm_start"
        )}
        description={t(
          cancel
            ? "connectors.actions.cancel_description"
            : "connectors.actions.start_description",
          {
            connector: row.connector,
            source: row.source_id,
          }
        )}
        confirmLabel={t(
          cancel ? "connectors.actions.cancel" : "connectors.actions.start"
        )}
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
            mutation.mutate(approval, { onSuccess: () => setApproval(null) });
        }}
      />
    </>
  );
}
