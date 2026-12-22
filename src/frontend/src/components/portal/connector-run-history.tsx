import {
  Fragment,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Activity, Ban, Check, Circle, Clock3, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Badge,
  Card,
  CardTitle,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@gears-frontx/ui-kit";

import type {
  ConnectorRun,
  ConnectorRunStage,
  SyncFact,
} from "@/api/connector-health-client";
import {
  describeDuration,
  describeSync,
  formatDuration,
  formatRecords,
  formatStarted,
  type ConnectorTone,
} from "@/lib/portal/connector-health";
import { summarizeRun } from "@/lib/portal/connector-run-timing";
import { describeRunState } from "@/lib/portal/connector-run-view";
import {
  describeRun,
  historyPriority,
  isActiveRun,
  isRunningSync,
  queueDetails,
  queueSeverity,
  representedJobs,
  runDuration,
  stageFailureDetails,
  stepDetail,
  stepLabel,
} from "@/lib/portal/connector-runs";
import { cn } from "@/lib/utils";
import { useHeightTransition } from "@/hooks/use-height-transition";
import {
  historySegmentStyle,
  TONE_BADGE,
  TONE_STYLE,
} from "./connector-health-tone";
import { ConnectorRunBands } from "./connector-run-bands";
import {
  ConnectorRunState,
  RunningSyncIndicator,
  RunTooltip,
} from "./connector-run-state";
import { ConnectorSyncTable } from "./connector-sync-table";
import { ConnectorRunPeriod, ConnectorTimestamp } from "./connector-timestamp";

function StepEvent({
  at,
  status,
  tone,
  duration,
  current,
  pending = false,
  notes,
  children,
}: {
  at: number | null;
  status: string;
  tone: ConnectorTone;
  duration: number | null;
  current: boolean;
  pending?: boolean;
  notes?: ReactNode;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const kind = describeRun(status).kind;
  const stateLabel = t(
    kind === "succeeded"
      ? "connectors.runs.step_complete"
      : `connectors.runs.${kind}`
  );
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
  const stamp = at == null ? undefined : new Date(at).toISOString();
  return (
    <li
      aria-current={current ? "step" : undefined}
      className="grid min-w-min grow basis-[calc((100%-0.375rem)/2)] grid-cols-[1rem_max-content_1fr] items-center gap-x-1 gap-y-0.5 rounded-md border px-1.5 py-0.5 text-xs sm:px-2 sm:py-1 @lg:basis-0"
    >
      <ConnectorTimestamp
        value={stamp}
        className="col-span-3 row-start-2 text-xs text-muted-foreground tabular-nums"
      />
      <span className="col-start-1 row-start-1 flex justify-center">
        <span
          role="img"
          aria-label={pending ? undefined : stateLabel}
          aria-hidden={pending || undefined}
          title={pending ? undefined : stateLabel}
          className={cn(
            "grid size-4 place-items-center rounded-full",
            pending
              ? "border border-dashed border-muted-foreground/50 bg-card"
              : TONE_STYLE[tone],
            current && "inset-ring-1 inset-ring-current/45"
          )}
        >
          {!pending &&
            (kind === "running" && current ? (
              <RunningSyncIndicator />
            ) : (
              <Icon className="size-3" aria-hidden="true" strokeWidth={2.5} />
            ))}
        </span>
      </span>
      <div className="col-start-2 row-start-1 whitespace-nowrap">
        {children}
      </div>
      <span className="col-start-3 row-start-1 text-right whitespace-nowrap text-muted-foreground tabular-nums">
        {formatDuration(duration)}
      </span>
      {notes}
    </li>
  );
}

type QueueTiming = NonNullable<ReturnType<typeof summarizeRun>["queued"]>;

function QueuedEvent({
  queue,
  timedOut = false,
}: {
  queue: QueueTiming;
  timedOut?: boolean;
}) {
  const { t } = useTranslation();
  const tone = timedOut ? "idle" : queue.tone;
  return (
    <StepEvent {...queue} status="queued" tone={tone}>
      <RunTooltip lines={queueDetails(queue.reasons, tone)}>
        {t("connectors.runs.queued")}
      </RunTooltip>
    </StepEvent>
  );
}

function WithdrawnLoads({ stages }: { stages: ConnectorRunStage[] }) {
  const { t } = useTranslation();
  return stages.flatMap((stage) => {
    const waits = stage.waits ?? [];
    return waits.map((wait, index) => {
      if (wait.kind !== "placement" || !wait.withdrawn_job) return null;
      const resent =
        (stage.airbyte_job_id && stage.airbyte_job_id !== wait.withdrawn_job) ||
        waits
          .slice(index + 1)
          .some(
            (later) =>
              later.kind === "placement" &&
              later.withdrawn_job &&
              later.withdrawn_job !== wait.withdrawn_job
          );
      const message = !wait.ended_at
        ? "connectors.runs.withdrawn.waiting"
        : resent
          ? "connectors.runs.withdrawn.resent"
          : "connectors.runs.withdrawn.closed";
      return (
        <p
          key={`${stage.attempt}:${wait.withdrawn_job}:${wait.started_at}`}
          className="col-span-3 wrap-anywhere text-muted-foreground"
        >
          {t(message)}
          {wait.reason && ` • ${wait.reason}`}
        </p>
      );
    });
  });
}

function Timeline({ run, asOf }: { run: ConnectorRun; asOf: string }) {
  const { t } = useTranslation();
  const timing = summarizeRun(run, asOf);
  const { connectionWait } = describeRunState(run, asOf, timing);
  const heading = t("connectors.runs.timeline");
  return (
    <section className="min-w-0 space-y-1.5">
      <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1 text-xs tabular-nums sm:text-sm">
        <strong className="min-w-0 font-semibold whitespace-normal">
          <ConnectorRunPeriod
            startedAt={run.started_at}
            finishedAt={run.finished_at}
          />
        </strong>
        <div className="flex min-w-0 items-start gap-2 text-xs text-muted-foreground">
          <span className="shrink-0">{runDuration(run, asOf)}</span>
          <ConnectorRunState
            run={run}
            asOf={asOf}
            timing={timing}
            inlineReason
          />
        </div>
      </div>
      <ConnectorRunBands timing={timing} />
      {timing.steps.length > 0 || timing.trailingQueue ? (
        <Card size="sm" className="min-w-0 px-2 py-1.5">
          <CardTitle render={<h5 />} className="text-sm">
            {heading}
          </CardTitle>
          <ol aria-label={heading} className="flex flex-wrap gap-1.5 pt-1.5">
            {timing.steps.map(({ step, queued, failure, ...event }) => {
              const state = describeRun(event.status);
              if (
                step === "bronze" &&
                connectionWait &&
                queued?.current &&
                event.at == null
              )
                return <QueuedEvent key={step} queue={queued} />;
              return (
                <Fragment key={step}>
                  {queued &&
                    (queued.current || failure?.status === "wait_timeout") && (
                      <QueuedEvent
                        queue={queued}
                        timedOut={failure?.status === "wait_timeout"}
                      />
                    )}
                  <StepEvent
                    {...event}
                    tone={state.tone}
                    pending={state.kind === "queued"}
                    notes={
                      step === "bronze" && (
                        <WithdrawnLoads
                          stages={run.stages.filter(
                            (stage) => stage.stage === "bronze"
                          )}
                        />
                      )
                    }
                  >
                    <RunTooltip
                      lines={[
                        stepDetail(step),
                        ...(failure ? stageFailureDetails(failure) : []),
                      ]}
                    >
                      <strong className="font-medium">{stepLabel(step)}</strong>
                    </RunTooltip>
                  </StepEvent>
                </Fragment>
              );
            })}
            {timing.trailingQueue && (
              <QueuedEvent queue={timing.trailingQueue} />
            )}
          </ol>
        </Card>
      ) : (
        <p className="text-xs text-muted-foreground">
          {t("connectors.runs.no_steps")}
        </p>
      )}
    </section>
  );
}

interface Props {
  runs: ConnectorRun[];
  syncs: SyncFact[];
  limit: number;
  asOf: string;
}

function recentHistory(runs: ConnectorRun[], syncs: SyncFact[], limit: number) {
  const jobs = new Set(runs.flatMap(representedJobs));
  const history: (ConnectorRun | SyncFact)[] = [
    ...runs,
    ...syncs.filter((sync) => !jobs.has(sync.job_id)),
  ];
  const start = (record: ConnectorRun | SyncFact) =>
    Date.parse(record.started_at ?? "") || 0;
  return history
    .sort(
      (a, b) => historyPriority(a) - historyPriority(b) || start(b) - start(a)
    )
    .slice(0, limit)
    .map((record) => ({
      id:
        "sync_id" in record ? `run:${record.sync_id}` : `job:${record.job_id}`,
      record,
    }));
}

function HistoricalLoad({ sync, asOf }: { sync: SyncFact; asOf: string }) {
  const { t } = useTranslation();
  const status = describeSync(sync);
  return (
    <section className="space-y-2">
      <h5 className="text-sm font-semibold">
        {t("connectors.history.load_utc", { step: stepLabel("bronze") })}
      </h5>
      <div className="flex flex-wrap items-center gap-2 text-xs tabular-nums">
        <ConnectorTimestamp value={sync.started_at} />
        <Badge variant={TONE_BADGE[status.tone]} data-tone={status.tone}>
          {status.label}
        </Badge>
      </div>
      <dl className="flex flex-wrap gap-4 text-xs">
        <div>
          <dt className="text-muted-foreground">{t("connectors.duration")}</dt>
          <dd>{describeDuration(sync, asOf).text}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">
            {t("connectors.history.records")}
          </dt>
          <dd>{formatRecords(sync.records_reported)}</dd>
        </div>
      </dl>
    </section>
  );
}

export function ConnectorRunHistory({ runs, syncs, limit, asOf }: Props) {
  const { t } = useTranslation();
  const heading = useId();
  const detailsId = `${heading}-detail`;
  const container = useRef<HTMLDivElement>(null);
  const [layout, setLayout] = useState<"narrow" | "stacked" | "wide">(
    "stacked"
  );
  const [selectedId, select] = useState<string | null>(null);

  useLayoutEffect(() => {
    const element = container.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    function updateLayout(width: number) {
      setLayout(width < 512 ? "narrow" : width >= 1040 ? "wide" : "stacked");
    }
    updateLayout(element.getBoundingClientRect().width);
    const observer = new ResizeObserver(([entry]) =>
      updateLayout(entry.contentRect.width)
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const history = recentHistory(runs, syncs, limit);
  const selected = history.find((item) => item.id === selectedId) ?? history[0];

  const [detailsRef, captureDetailsHeight] = useHeightTransition<HTMLElement>(
    selected?.id
  );
  const inlineDetails = layout === "narrow" && selectedId !== null;

  function openRun(id: string) {
    if (id !== selected?.id) captureDetailsHeight();
    select(id);
    requestAnimationFrame(() => {
      const details = detailsRef.current;
      details?.focus({ preventScroll: true });
      details?.scrollIntoView?.({ block: "nearest" });
    });
  }

  const details = selected && (
    <section
      ref={detailsRef}
      id={detailsId}
      aria-labelledby={`${detailsId}-heading`}
      tabIndex={-1}
      className="min-w-0 scroll-mt-16 space-y-1.5 rounded-md border bg-muted/20 p-2 whitespace-normal focus-visible:outline-2 focus-visible:outline-offset-2 @min-[1040px]:col-start-2 @min-[1040px]:row-start-1 @min-[1040px]:p-3"
    >
      <h4 id={`${detailsId}-heading`} className="text-xs font-semibold">
        {t("connectors.runs.selected")}
      </h4>
      {"sync_id" in selected.record ? (
        <Timeline run={selected.record} asOf={asOf} />
      ) : (
        <HistoricalLoad sync={selected.record} asOf={asOf} />
      )}
    </section>
  );

  return (
    <div
      ref={container}
      className="@container min-w-0 space-y-1.5 whitespace-normal sm:space-y-2"
    >
      <section aria-labelledby={heading} className="space-y-1.5 sm:space-y-2">
        <div className="flex items-center gap-3">
          <h3 id={heading} className="shrink-0 text-sm font-semibold">
            {t("connectors.history.heading")}
            {history.length > 0 && ` · ${history.length}`}
          </h3>
          {history.length > 0 && (
            <ol
              aria-label={t("connectors.history.statuses_label")}
              className="grid max-w-xs min-w-0 flex-1"
              style={{
                gridTemplateColumns: `repeat(${history.length}, 1fr)`,
              }}
            >
              {history.map(({ id, record }) => {
                const running = isRunningSync(record);
                const state =
                  "sync_id" in record
                    ? describeRunState(record, asOf)
                    : describeSync(record);
                const severity =
                  "kind" in state && state.kind === "queued"
                    ? queueSeverity(state.tone)
                    : null;
                const label = [
                  formatStarted(record.started_at),
                  state.label,
                  severity,
                ]
                  .filter(Boolean)
                  .join(" · ");
                return (
                  <li
                    key={id}
                    className={cn("group", running ? "min-w-5" : "min-w-0")}
                  >
                    <Tooltip>
                      <TooltipTrigger
                        render={<button type="button" />}
                        className="relative block h-7 w-full min-w-0 cursor-pointer hover:brightness-90 focus-visible:z-10 focus-visible:outline-2 focus-visible:outline-ring"
                        aria-label={label}
                        aria-pressed={id === selected?.id}
                        aria-controls={detailsId}
                        onClick={() => openRun(id)}
                      >
                        <span
                          aria-hidden="true"
                          className={cn(
                            "absolute inset-x-0 top-1/2 grid h-3 -translate-y-1/2 place-items-center border-background/50 group-not-last:border-r group-first:rounded-l-full group-last:rounded-r-full",
                            running && "h-4 text-primary-foreground",
                            historySegmentStyle(record.status, state.tone)
                          )}
                        >
                          {running && <RunningSyncIndicator />}
                        </span>
                        {id === selected?.id && (
                          <span
                            aria-hidden="true"
                            className="absolute inset-x-0 bottom-0.5 mx-auto h-0.5 max-w-6 rounded-full bg-foreground"
                          />
                        )}
                      </TooltipTrigger>
                      <TooltipContent role="tooltip">{label}</TooltipContent>
                    </Tooltip>
                  </li>
                );
              })}
            </ol>
          )}
        </div>
        {selected ? (
          <div className="grid min-w-0 gap-2 @min-[1040px]:grid-cols-[minmax(0,6fr)_minmax(0,5fr)] @min-[1040px]:items-start @min-[1040px]:gap-4">
            {layout === "stacked" && details}
            <div className="min-w-0 @min-[1040px]:col-start-1 @min-[1040px]:row-start-1">
              <ConnectorSyncTable
                id={`${heading}-table`}
                selection={{
                  selectedId: selected.id,
                  detailsId,
                  inlineDetails: inlineDetails ? details : undefined,
                  onSelect: openRun,
                }}
                rows={history.map(({ id, record }) => {
                  if ("sync_id" in record)
                    return {
                      id,
                      status: describeRunState(record, asOf),
                      started: record.started_at,
                      duration: runDuration(record, asOf),
                      inFlight: isActiveRun(record),
                      running: isRunningSync(record),
                      records: record.records_reported,
                    };

                  const state = describeSync(record);
                  const duration = describeDuration(record, asOf);
                  return {
                    id,
                    status: state,
                    started: record.started_at,
                    duration: duration.text,
                    inFlight: duration.inFlight,
                    running: isRunningSync(record),
                    records: record.records_reported,
                  };
                })}
              />
            </div>
            {layout !== "stacked" && !inlineDetails && details}
          </div>
        ) : (
          <p className="text-sm text-muted-foreground">
            {t("connectors.history.empty")}
          </p>
        )}
      </section>
    </div>
  );
}
