import { Button } from "@gears-frontx/ui-kit";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type {
  ConnectorRun,
  ConnectorSyncAction as SyncAction,
} from "@/api/connector-health-client";
import { refusalSentence } from "@/api/connectors-client";
import { ConfirmDialog } from "@/components/confirm-dialog";
import {
  rowId,
  rowLabel,
  type ConnectorRow,
} from "@/lib/portal/connector-rows";
import { isActiveRun } from "@/lib/portal/connector-runs";
import { cn } from "@/lib/utils";
import { useConnectorSyncAction } from "@/queries/connector-health";

export function ConnectorSyncAction({
  row,
  run,
  startable,
}: {
  row: ConnectorRow;
  run?: ConnectorRun | null;
  startable: boolean;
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

  if (!row.source_id || (!activeRun && !startable)) return null;

  const label = t(
    mutation.awaitingObservation
      ? "connectors.actions.starting"
      : activeRun
        ? "connectors.actions.cancel"
        : "connectors.actions.start"
  );
  const cancel = approval?.kind === "cancel";
  const approvalStale =
    asking &&
    (approval?.kind === "cancel"
      ? activeRun?.sync_id !== approval.runId ||
        (activeRun.execution_started_at ?? activeRun.started_at) !==
          approval.executionStartedAt
      : activeRun !== null || !startable);

  return (
    <>
      <Button
        ref={button}
        type="button"
        size="sm"
        variant="outline"
        className={cn("w-24", activeRun && !waiting && "text-destructive")}
        aria-busy={waiting}
        disabled={waiting}
        onClick={() => {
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
        }}
      >
        {label}
      </Button>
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
            ? (refusalSentence(mutation.error) ??
              t(
                cancel
                  ? "connectors.actions.cancel_failed"
                  : "connectors.actions.start_failed"
              ))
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
