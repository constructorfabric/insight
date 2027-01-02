import { useId, type ReactNode } from "react";
import {
  Activity,
  Ban,
  Check,
  Circle,
  Clock3,
  LoaderCircle,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Tooltip, TooltipContent, TooltipTrigger } from "@gears-frontx/ui-kit";

import type { ConnectorHealth } from "@/api/connector-health-client";
import {
  UNMEASURED,
  connectorTimestamp,
  describeAge,
  describeSync,
  elapsedMs,
  formatStarted,
  holderStartTime,
  type ConnectorTone,
} from "@/lib/portal/connector-health";
import { describeRunState } from "@/lib/portal/connector-run-view";
import {
  describeQueued,
  describeRun,
  hasActiveSync,
  projectRun,
  queueDetails,
  queueReason,
  type ConnectionWait,
} from "@/lib/portal/connector-runs";
import { cn } from "@/lib/utils";
import { TONE_STYLE } from "./connector-health-tone";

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
          {lines.map((line, index) => (
            <span key={index}>{line}</span>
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
          : t("connectors.runs.after_another_sync")}
      </span>
    </RunTooltip>
  );
}

export function RunMark({
  status,
  tone,
  label,
  title,
  current = false,
  pending = false,
}: {
  status: string;
  tone: ConnectorTone;
  label: string;
  title?: string;
  current?: boolean;
  pending?: boolean;
}) {
  const Icon =
    status === "succeeded"
      ? Check
      : status === "cancelled"
        ? Ban
        : tone === "failing"
          ? X
          : status === "queued"
            ? Clock3
            : tone === "active"
              ? Activity
              : Circle;
  return (
    <span
      role="img"
      aria-label={pending ? undefined : label}
      aria-hidden={pending || undefined}
      title={pending ? undefined : title}
      className={cn(
        "grid size-4 place-items-center rounded-full",
        pending
          ? "border border-dashed border-muted-foreground/50 bg-card"
          : TONE_STYLE[tone],
        current && "inset-ring-1 inset-ring-current/45"
      )}
    >
      {!pending &&
        (describeRun(status).kind === "running" && current ? (
          <RunningSyncIndicator />
        ) : (
          <Icon className="size-3" aria-hidden="true" strokeWidth={2.5} />
        ))}
    </span>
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
  const active = hasActiveSync(row);
  if (!active && !started)
    return <span className="text-muted-foreground">{UNMEASURED}</span>;

  const queued = describeQueued(row, asOf);
  const run =
    row.latest_run && describeRunState(projectRun(row.latest_run), asOf);
  const outcome = run ?? (row.last_sync && describeSync(row.last_sync));
  const status = (row.latest_run ?? row.last_sync)?.status ?? "unknown";
  const problem =
    !active && (status === "cancelled" || outcome?.tone === "failing")
      ? outcome
      : null;

  return (
    <RunTooltip
      lines={[
        ...(problem ? [problem.label] : []),
        ...(started ? [`${formatStarted(startedAt)} UTC`] : []),
        ...(queued && run ? queueDetails(run.queueReasons, run.tone) : []),
      ]}
      propagateClick
    >
      {queued ? (
        <span className="whitespace-nowrap">{queued}</span>
      ) : active ? (
        <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
          <RunningSyncIndicator />
          {t("connectors.sync_running")}
        </span>
      ) : (
        <span className="inline-flex items-center gap-1 whitespace-nowrap">
          <time dateTime={started?.iso}>
            {describeAge(elapsedMs(asOf, startedAt) ?? 0)}
          </time>
          {problem && (
            <RunMark
              status={status}
              tone={problem.tone}
              label={problem.label}
            />
          )}
        </span>
      )}
    </RunTooltip>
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
