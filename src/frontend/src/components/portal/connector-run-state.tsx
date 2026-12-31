import { useId, type ReactNode } from "react";
import { Info, LoaderCircle } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Badge,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@gears-frontx/ui-kit";

import type { ConnectorRun } from "@/api/connector-health-client";
import { holderStartTime } from "@/lib/portal/connector-health";
import type { RunTiming } from "@/lib/portal/connector-run-timing";
import { describeRunState } from "@/lib/portal/connector-run-view";
import {
  queueDetails,
  queueReason,
  type ConnectionWait,
  stageFailureDetails,
  stageFailureReason,
} from "@/lib/portal/connector-runs";
import { cn } from "@/lib/utils";
import { TONE_BADGE } from "./connector-health-tone";

export function RunTooltip({
  children,
  lines,
  propagateClick = false,
}: {
  children: ReactNode;
  lines: string[];
  propagateClick?: boolean;
}) {
  const id = useId();
  if (!lines.length) return children;

  return (
    <Tooltip>
      <TooltipTrigger
        aria-describedby={id}
        render={
          <span
            tabIndex={0}
            onClick={
              propagateClick ? undefined : (event) => event.stopPropagation()
            }
          />
        }
        className="cursor-help"
      >
        {children}
      </TooltipTrigger>
      <TooltipContent id={id} role="tooltip">
        <div className="flex flex-col gap-1">
          {lines.map((line) => (
            <span key={line}>{line}</span>
          ))}
        </div>
      </TooltipContent>
    </Tooltip>
  );
}

export function ConnectionHint({
  wait,
  runStartedAt,
}: {
  wait: ConnectionWait;
  runStartedAt: string | null | undefined;
}) {
  const { t } = useTranslation();
  const time = holderStartTime(wait.holder_started_at, runStartedAt);
  return (
    <RunTooltip lines={[queueReason(wait)]} propagateClick>
      <span className="text-xs whitespace-nowrap text-muted-foreground tabular-nums">
        {time
          ? t("connectors.runs.after_sync", { time })
          : t("connectors.runs.connection_lock")}
      </span>
    </RunTooltip>
  );
}

export function ConnectorRunState({
  run,
  asOf,
  timing,
  showRunning = false,
  inlineReason = false,
  chipOnly = false,
  muted = false,
}: {
  run: ConnectorRun;
  asOf: string;
  timing?: RunTiming;
  showRunning?: boolean;
  inlineReason?: boolean;
  chipOnly?: boolean;
  muted?: boolean;
}) {
  const { t } = useTranslation();
  const view = describeRunState(run, asOf, timing);
  const detail =
    view.kind === "queued"
      ? queueDetails(view.queueReasons, view.tone)
      : view.failure
        ? stageFailureDetails(view.failure)
        : [];

  const running = t("connectors.runs.running");
  const label =
    showRunning && view.kind === "running" && view.label !== running
      ? t("connectors.runs.running_step", { step: view.label })
      : view.label;
  const reason = view.failure
    ? stageFailureReason(view.failure)
    : view.state === "wait_timeout"
      ? t("connectors.runs.reason.wait_timeout")
      : null;
  const chipReason = chipOnly && view.kind === "failed" ? reason : null;
  const lines = chipReason ? [chipReason] : detail;
  return (
    <div
      className={cn(
        "flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1",
        inlineReason && "sm:flex-nowrap"
      )}
    >
      <RunTooltip lines={inlineReason && view.connectionWait ? [] : lines}>
        {view.badge === null ? (
          <span data-tone={view.tone} className="text-xs text-muted-foreground">
            {view.label}
          </span>
        ) : (
          <Badge
            variant={muted ? "secondary" : TONE_BADGE[view.tone]}
            data-tone={view.tone}
            className={cn(
              inlineReason && "sm:whitespace-nowrap",
              !inlineReason && !chipOnly && "whitespace-normal"
            )}
          >
            {view.kind === "running" && <RunningSyncIndicator />}
            {label}
            {chipReason && <Info aria-hidden="true" className="size-3.5" />}
          </Badge>
        )}
      </RunTooltip>
      {inlineReason && view.connectionWait && (
        <ConnectionHint
          wait={view.connectionWait}
          runStartedAt={run.started_at}
        />
      )}
      {!chipOnly && view.kind === "failed" && reason && (
        <span
          className={cn(
            "basis-full text-xs whitespace-normal text-muted-foreground",
            inlineReason && "sm:basis-auto"
          )}
        >
          {reason}
        </span>
      )}
    </div>
  );
}

export function RunningSyncIndicator({ className }: { className?: string }) {
  return (
    <LoaderCircle
      aria-hidden="true"
      data-slot="running-sync-indicator"
      className={cn("size-3.5 shrink-0 motion-safe:animate-spin", className)}
      strokeWidth={2.5}
    />
  );
}
