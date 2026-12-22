import { useId, type ReactNode } from "react";
import { LoaderCircle } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Badge,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@gears-frontx/ui-kit";

import type {
  ConnectorHealth,
  ConnectorRun,
} from "@/api/connector-health-client";
import i18n from "@/i18n";
import {
  UNMEASURED,
  connectorTimestamp,
  describeAge,
  elapsedMs,
  formatStarted,
} from "@/lib/portal/connector-health";
import type { RunTiming } from "@/lib/portal/connector-run-timing";
import { describeRunState } from "@/lib/portal/connector-run-view";
import {
  isSyncing,
  queueDetails,
  stageFailureDetails,
  stageFailureReason,
} from "@/lib/portal/connector-runs";
import { cn } from "@/lib/utils";
import { TONE_BADGE } from "./connector-health-tone";

export function RunTooltip({
  children,
  lines,
  passClick = false,
}: {
  children: ReactNode;
  lines: string[];
  passClick?: boolean;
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
            onClick={passClick ? undefined : (event) => event.stopPropagation()}
          />
        }
        className="cursor-help"
      >
        {children}
      </TooltipTrigger>
      <TooltipContent id={id} role="tooltip">
        <div className="flex flex-col gap-1">
          {lines.map((line, index) => (
            <span key={index}>{line}</span>
          ))}
        </div>
      </TooltipContent>
    </Tooltip>
  );
}

export function ConnectorRunState({
  run,
  asOf,
  timing,
  inlineReason = false,
}: {
  run: ConnectorRun;
  asOf: string;
  timing?: RunTiming;
  inlineReason?: boolean;
}) {
  const view = describeRunState(run, asOf, timing);
  const detail =
    view.kind === "queued"
      ? queueDetails(view.queueReasons, view.tone)
      : view.failure
        ? stageFailureDetails(view.failure)
        : [];
  const reason =
    view.kind !== "failed"
      ? null
      : view.failure
        ? stageFailureReason(view.failure)
        : view.state === "wait_timeout"
          ? i18n.t("connectors.runs.reason.wait_timeout")
          : null;

  return (
    <div
      className={cn(
        "flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1",
        inlineReason && "sm:flex-nowrap"
      )}
    >
      <RunTooltip lines={detail}>
        <Badge
          variant={TONE_BADGE[view.tone]}
          data-tone={view.tone}
          className={
            inlineReason ? "sm:whitespace-nowrap" : "whitespace-normal"
          }
        >
          {view.kind === "running" && <RunningSyncIndicator />}
          {view.label}
        </Badge>
      </RunTooltip>
      {reason && (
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

export function ConnectorLastSync({
  row,
  asOf,
}: {
  row: ConnectorHealth;
  asOf: string;
}) {
  const { t } = useTranslation();
  const startedAt = (row.latest_run ?? row.last_sync)?.started_at;
  const started = connectorTimestamp(startedAt);
  const syncing = isSyncing(row);
  if (!syncing && !started) return UNMEASURED;

  return (
    <RunTooltip
      lines={started ? [`${formatStarted(startedAt)} UTC`] : []}
      passClick
    >
      {syncing ? (
        <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
          <RunningSyncIndicator />
          {t("connectors.sync_running")}
        </span>
      ) : (
        <time dateTime={started?.iso} className="whitespace-nowrap">
          {describeAge(elapsedMs(asOf, startedAt) ?? 0)}
        </time>
      )}
    </RunTooltip>
  );
}

export function RunningSyncIndicator() {
  return (
    <LoaderCircle
      aria-hidden="true"
      data-slot="running-sync-indicator"
      className="size-3.5 shrink-0 motion-safe:animate-spin"
      strokeWidth={2.5}
    />
  );
}
