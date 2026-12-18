import { useId, type ReactNode } from "react";
import { LoaderCircle } from "lucide-react";
import {
  Badge,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@gears-frontx/ui-kit";

import type { ConnectorRun, SyncFact } from "@/api/connector-health-client";
import i18n from "@/i18n";
import {
  UNMEASURED,
  describeSync,
  formatShortStarted,
  formatStarted,
} from "@/lib/portal/connector-health";
import type { RunTiming } from "@/lib/portal/connector-run-timing";
import { describeRunState } from "@/lib/portal/connector-run-view";
import {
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
          {lines.map((line) => (
            <span key={line}>{line}</span>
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
  const { view, detail, reason } = runNotes(run, asOf, timing);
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

function runNotes(run: ConnectorRun, asOf: string, timing?: RunTiming) {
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
  return { view, detail, reason };
}

export function ConnectorLastSync({
  run,
  sync,
  startedAt,
  asOf,
}: {
  run: ConnectorRun | null;
  sync: SyncFact | null | undefined;
  startedAt: string | null | undefined;
  asOf: string;
}) {
  const notes = run ? runNotes(run, asOf) : null;
  const result = notes ? notes.view : sync ? describeSync(sync) : null;
  const time = formatShortStarted(startedAt, asOf);
  if (!result && !time) return UNMEASURED;

  const lines = [
    ...(time ? [`${formatStarted(startedAt)} UTC`] : []),
    ...(notes?.reason ? [notes.reason] : []),
    ...(notes?.detail ?? []),
  ];
  const running = notes
    ? notes.view.kind === "running"
    : result?.state === "syncing";
  return (
    <RunTooltip lines={lines} passClick>
      <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
        {result && (
          <Badge variant={TONE_BADGE[result.tone]} data-tone={result.tone}>
            {running && <RunningSyncIndicator />}
            {result.label}
          </Badge>
        )}
        {/* INVARIANT: below a 48rem table the time does not fit beside Actions; the tooltip carries it. */}
        {time && (
          <time
            dateTime={startedAt ?? undefined}
            className={result ? "hidden @3xl:inline" : undefined}
          >
            {time}
          </time>
        )}
      </span>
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
