import { Fragment, useId, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Tooltip, TooltipContent, TooltipTrigger } from "@gears-frontx/ui-kit";

import type {
  ConnectorRun,
  ConnectorRunStage,
  SyncFact,
} from "@/api/connector-health-client";
import {
  describeDuration,
  describeSync,
  formatDuration,
  formatStarted,
  type ConnectorTone,
} from "@/lib/portal/connector-health";
import { summarizeRun } from "@/lib/portal/connector-run-timing";
import { describeRunState } from "@/lib/portal/connector-run-view";
import {
  compareHistory,
  describeRun,
  isActiveRun,
  isRunningSync,
  queueDetails,
  queueSeverity,
  representedJobs,
  runDuration,
  stageFailureReason,
  stepLabel,
} from "@/lib/portal/connector-runs";
import { cn } from "@/lib/utils";
import { useHeightTransition } from "@/hooks/use-height-transition";
import { historySegmentStyle } from "./connector-health-tone";
import {
  RunMark,
  RunningSyncIndicator,
  RunTooltip,
} from "./connector-run-state";
import { ConnectorSyncTable } from "./connector-sync-table";

function StepEvent({
  status,
  tone,
  duration,
  current,
  pending = false,
  notes,
  children,
}: {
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
  return (
    <li
      aria-current={current ? "step" : undefined}
      className="grid min-w-min grow basis-[calc((100%-0.375rem)/2)] grid-cols-[1rem_max-content_1fr] content-start items-center gap-x-1 gap-y-0.5 rounded-md border px-1.5 py-0.5 text-xs has-[p]:basis-full sm:px-2 sm:py-1 @lg:not-has-[p]:basis-0"
    >
      <span className="flex justify-center">
        <RunMark
          status={status}
          tone={tone}
          label={stateLabel}
          title={stateLabel}
          current={current}
          pending={pending}
        />
      </span>
      <div className="whitespace-nowrap">{children}</div>
      <span className="text-right whitespace-nowrap text-muted-foreground tabular-nums">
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
    <StepEvent
      status="queued"
      tone={tone}
      duration={queue.duration}
      current={queue.current}
    >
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
        <StepNote
          key={`${stage.attempt}:${wait.withdrawn_job}:${wait.started_at}`}
        >
          {t(message)}
        </StepNote>
      );
    });
  });
}

function RunSteps({ run, asOf }: { run: ConnectorRun; asOf: string }) {
  const { t } = useTranslation();
  const timing = summarizeRun(run, asOf);
  const { connectionWait } = describeRunState(run, asOf, timing);
  const waited = timing.queued?.current ? undefined : timing.queued;
  if (timing.steps.length === 0 && !timing.trailingQueue) return <NoSteps />;

  return (
    <ol
      aria-label={t("connectors.runs.steps")}
      className="flex flex-wrap gap-1.5"
    >
      {waited && (
        <QueuedEvent
          queue={waited}
          timedOut={timing.steps.some(
            ({ failure }) => failure?.status === "wait_timeout"
          )}
        />
      )}
      {timing.steps.map(({ step, at, queued, failure, ...event }) => {
        const state = describeRun(event.status);
        if (connectionWait && queued?.current && at == null)
          return <QueuedEvent key={step} queue={queued} />;
        const reason = failure && stageFailureReason(failure);
        return (
          <Fragment key={step}>
            {queued?.current && <QueuedEvent queue={queued} />}
            <StepEvent
              {...event}
              tone={state.tone}
              pending={state.kind === "queued"}
              notes={
                <>
                  {step === "bronze" && (
                    <WithdrawnLoads
                      stages={run.stages.filter(
                        (stage) => stage.stage === "bronze"
                      )}
                    />
                  )}
                  {reason && <StepNote>{reason}</StepNote>}
                </>
              }
            >
              <strong className="font-medium">{stepLabel(step)}</strong>
            </StepEvent>
          </Fragment>
        );
      })}
      {timing.trailingQueue && <QueuedEvent queue={timing.trailingQueue} />}
    </ol>
  );
}

function StepNote({ children }: { children: ReactNode }) {
  return (
    <p className="col-span-3 wrap-anywhere text-muted-foreground">{children}</p>
  );
}

function NoSteps() {
  const { t } = useTranslation();
  return (
    <p className="text-xs text-muted-foreground">
      {t("connectors.runs.no_steps")}
    </p>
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
  return history
    .sort(compareHistory)
    .slice(0, limit)
    .map((record) => ({
      id:
        "sync_id" in record ? `run:${record.sync_id}` : `job:${record.job_id}`,
      record,
    }));
}

export function ConnectorRunHistory({ runs, syncs, limit, asOf }: Props) {
  const { t } = useTranslation();
  const heading = useId();
  const detailsId = `${heading}-detail`;
  const [choice, setChoice] = useState<{ id: string } | null>(null);

  const history = recentHistory(runs, syncs, limit);
  const selected = history.find((item) => item.id === choice?.id) ?? history[0];

  const [detailsRef, captureDetailsHeight] = useHeightTransition<HTMLElement>(
    selected?.id
  );

  function openRun(id: string) {
    if (id !== selected?.id) captureDetailsHeight();
    setChoice({ id });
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
      aria-label={t("connectors.runs.steps")}
      tabIndex={-1}
      className="min-w-0 scroll-mt-16 py-1 whitespace-normal focus-visible:outline-2 focus-visible:outline-offset-2"
    >
      {"sync_id" in selected.record ? (
        <RunSteps run={selected.record} asOf={asOf} />
      ) : (
        <NoSteps />
      )}
    </section>
  );

  return (
    <div className="@container min-w-0 space-y-1.5 whitespace-normal sm:space-y-2">
      <section aria-labelledby={heading} className="space-y-1.5 sm:space-y-2">
        <div className="flex items-center gap-3">
          <h3 id={heading} className="shrink-0 text-sm font-semibold">
            {t("connectors.history.heading")}
            {history.length > 0 && ` · ${history.length}`}
          </h3>
          {history.length > 1 && (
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
          <ConnectorSyncTable
            id={`${heading}-table`}
            selection={{
              selectedId: selected.id,
              choice,
              detailsId,
              details,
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
        ) : (
          <p className="text-sm text-muted-foreground">
            {t("connectors.history.empty")}
          </p>
        )}
      </section>
    </div>
  );
}
