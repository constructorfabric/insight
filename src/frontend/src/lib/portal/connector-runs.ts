import type {
  ConnectorHealth,
  ConnectorRun,
  ConnectorRunStage,
  SyncFact,
} from "@/api/connector-health-client";
import i18n from "@/i18n";
import {
  describeDuration,
  elapsedMs,
  formatDuration,
  formatStarted,
  isActiveSync,
  parseStamp,
  UNMEASURED,
  type ConnectorTone,
} from "./connector-health";

export const RUN_STEPS = ["bronze", "silver", "identity", "gold"] as const;
export type RunStep = (typeof RUN_STEPS)[number];

const steps = new Map<string, RunStep>([
  ["bronze", "bronze"],
  ["transform-staging", "silver"],
  ["transform-jira-staging", "silver"],
  ["identity-seed", "identity"],
  ["transform-legacy", "gold"],
  ["transform-jira-silver", "gold"],
]);

export const stepForStage = (stage: string) => steps.get(stage);
export const stepLabel = (step: RunStep) =>
  i18n.t(`connectors.runs.step.${step}.label`);
export const stepDetail = (step: RunStep) =>
  i18n.t(`connectors.runs.step.${step}.detail`);

const states = {
  running: ["running", "active"],
  cancelling: ["cancelling", "active"],
  coalesced: ["coalesced", "idle"],
  queued: ["queued", "idle"],
  starting: ["queued", "idle"],
  loading: ["running", "active"],
  transforming: ["running", "active"],
  checking_start: ["queued", "idle"],
  wait_warning: ["queued", "unknown"],
  wait_timeout: ["failed", "failing"],
  succeeded: ["succeeded", "ok"],
  failed: ["failed", "failing"],
  not_started: ["failed", "failing"],
  cancelled: ["cancelled", "idle"],
  unknown: ["unknown", "unknown"],
} as const satisfies Record<string, readonly [string, ConnectorTone]>;

export function describeRun(status: string) {
  const state = Object.hasOwn(states, status)
    ? (status as keyof typeof states)
    : "unknown";
  const [kind, tone] = states[state];
  return { state, kind, tone, label: i18n.t(`connectors.runs.${kind}`) };
}

const failures = new Set(["failed", "not_started", "wait_timeout"]);
const terminal = new Set(["succeeded", "cancelled", "coalesced", ...failures]);
export const isTerminalRunStatus = (status: string) => terminal.has(status);
const HOUR_MS = 3_600_000;

const queryError = (stage: ConnectorRunStage) =>
  /^clickhouse_query_error:(\d+):([A-Z0-9_]+)$/.exec(stage.reason ?? "");

export function stageFailureReason(stage: ConnectorRunStage): string {
  const error = queryError(stage);
  if (error)
    return i18n.t(
      error[2] === "UNKNOWN_IDENTIFIER"
        ? "connectors.runs.reason.unknown_identifier"
        : "connectors.runs.reason.query_error"
    );
  if (stage.status === "wait_timeout")
    return i18n.t("connectors.runs.reason.wait_timeout");
  return stage.reason
    ? i18n.t(`connectors.runs.reason.${stage.reason}`, {
        defaultValue: i18n.t("connectors.runs.unfamiliar_failure_reason"),
      })
    : i18n.t("connectors.runs.no_failure_reason");
}

export function stageFailureDetails(stage: ConnectorRunStage): string[] {
  const error = queryError(stage);
  const details = [stage.stage];
  if (error)
    details.push(
      i18n.t("connectors.runs.query_error_detail", {
        code: error[1],
        name: error[2],
      })
    );
  else if (stage.reason) details.push(stage.reason);
  return details;
}

function latestStageAttempts(stages: ConnectorRunStage[]): ConnectorRunStage[] {
  const latest = new Map<string, ConnectorRunStage>();
  for (const stage of stages) {
    const previous = latest.get(stage.stage);
    if (!previous || stage.attempt >= previous.attempt)
      latest.set(stage.stage, stage);
  }
  return stages.filter((stage) => latest.get(stage.stage) === stage);
}

export function stepFailure(stages: ConnectorRunStage[]) {
  return latestStageAttempts(stages).findLast((stage) =>
    failures.has(stage.status)
  );
}

function firstStageStart(stages: ConnectorRunStage[]) {
  let first: number | null = null;
  for (const stage of stages) {
    const start = parseStamp(stage.started_at);
    if (start != null && (first == null || start < first)) first = start;
  }
  return first == null ? null : new Date(first).toISOString();
}

function hasUnobservedBronze(stages: ConnectorRunStage[]) {
  return latestStageAttempts(stages).some(
    (stage) =>
      stage.stage === "bronze" &&
      stage.started_at == null &&
      (["succeeded", "failed", "loading", "transforming"].includes(
        stage.status
      ) ||
        (stage.status === "cancelled" && !stage.waits?.length))
  );
}

function measuredDuration(
  run: ConnectorRun,
  stages: ConnectorRunStage[],
  end?: string | null
) {
  if (!end) return run.duration_ms;
  const first = firstStageStart(stages);
  if (first && !hasUnobservedBronze(stages)) return elapsedMs(end, first);

  const start = parseStamp(run.started_at);
  const stop = parseStamp(end);
  if (start == null || stop == null || stop < start) return run.duration_ms;
  let duration = stop - start;
  let cursor = start;
  for (const wait of stages[0]?.waits ?? []) {
    const from = Math.max(cursor, parseStamp(wait.started_at) ?? stop);
    const to = Math.min(
      stop,
      parseStamp(wait.ended_at ?? stages[0].finished_at) ?? stop
    );
    if (to <= from) continue;
    if (to === stop) return null;
    duration -= to - from;
    cursor = to;
  }
  return duration;
}

export function projectRun(run: ConnectorRun): ConnectorRun {
  const stages = run.stages.filter(
    (stage) => stage.stage !== "connector-checks"
  );
  const attempts = latestStageAttempts(stages);
  const execution = parseStamp(run.execution_started_at);
  const executionAttempts = attempts.filter((stage) => {
    const ended = parseStamp(stage.finished_at);
    return execution == null || ended == null || ended >= execution;
  });
  const failure = executionAttempts.findLast((stage) =>
    failures.has(stage.status)
  );
  const gold = (
    run.status === "succeeded" ? attempts : executionAttempts
  ).filter((stage) => stepForStage(stage.stage) === "gold");

  if (failure?.status === "not_started" || failure?.status === "wait_timeout") {
    const finished_at = failure.finished_at ?? run.finished_at;
    const duration_ms = measuredDuration(run, stages, finished_at);
    return { ...run, stages, status: failure.status, finished_at, duration_ms };
  }

  const goldCompleted =
    gold.length > 0 && gold.every((stage) => stage.status === "succeeded");
  const checksWithoutGold =
    execution == null && gold.length === 0 && stages.length < run.stages.length;
  if (failure || (!goldCompleted && !checksWithoutGold)) {
    if (
      run.finished_at &&
      (stages[0]?.waits?.length || hasUnobservedBronze(stages))
    ) {
      const duration_ms = measuredDuration(run, stages, run.finished_at);
      return { ...run, stages, duration_ms };
    }
    return stages.length === run.stages.length ? run : { ...run, stages };
  }

  const ready = Math.max(
    ...gold.map((stage) => parseStamp(stage.finished_at) ?? NaN)
  );
  if (Number.isFinite(ready)) {
    const finished_at = new Date(ready).toISOString();
    const duration_ms = measuredDuration(run, stages, finished_at);
    return { ...run, stages, status: "succeeded", finished_at, duration_ms };
  }

  if (run.status === "succeeded") return { ...run, stages };
  return {
    ...run,
    stages,
    status: "succeeded",
    finished_at: null,
    duration_ms: null,
  };
}

export function queueTone(
  duration: number,
  tone: ConnectorTone,
  warningDuration = duration
): ConnectorTone {
  if (tone === "failing" || duration > 6 * HOUR_MS) return "failing";
  if (tone === "unknown" || warningDuration > 3 * HOUR_MS) return "unknown";
  return "idle";
}

type StageWait = NonNullable<ConnectorRunStage["waits"]>[number];
export type ConnectionWait = Extract<StageWait, { kind: "connection" }>;

export function queueReason(wait: StageWait): string {
  if (wait.kind === "connection") {
    const started = formatStarted(wait.holder_started_at);
    return started === UNMEASURED
      ? i18n.t("connectors.runs.queue_reason.connection")
      : i18n.t("connectors.runs.queue_reason.connection_holder", { started });
  }
  if (wait.kind === "lock" && wait.holder)
    return i18n.t("connectors.runs.queue_reason.lock_holder", {
      holder: wait.holder,
    });
  if (wait.kind === "placement") {
    const { blocked_by_sync, reason } = wait;
    if (blocked_by_sync && reason)
      return i18n.t("connectors.runs.queue_reason.placement_blocked_reason", {
        reason,
      });
    if (blocked_by_sync)
      return i18n.t("connectors.runs.queue_reason.placement_blocked");
    if (reason)
      return i18n.t("connectors.runs.queue_reason.placement_reason", {
        reason,
      });
  }
  return i18n.t(`connectors.runs.queue_reason.${wait.kind}`);
}

export function representedJobs(run: ConnectorRun): string[] {
  return run.stages.flatMap(({ airbyte_job_id, waits }) =>
    [
      airbyte_job_id,
      ...(waits ?? []).map((wait) =>
        wait.kind === "placement" ? wait.withdrawn_job : null
      ),
    ].filter((job): job is string => job != null)
  );
}

export function queueDetails(reasons: string[], tone: ConnectorTone): string[] {
  const severity = queueSeverity(tone);
  return severity ? [...reasons, severity] : reasons;
}

export function queueSeverity(tone: ConnectorTone) {
  if (tone === "unknown") return i18n.t("connectors.runs.queue_warning");
  if (tone === "failing") return i18n.t("connectors.runs.reason.wait_timeout");
  return null;
}

export function isActiveRun(run: ConnectorRun): boolean {
  return run.finished_at == null && !isTerminalRunStatus(run.status);
}

export function hasActiveSync({
  latest_run,
  last_sync,
}: Pick<ConnectorHealth, "latest_run" | "last_sync">): boolean {
  if (latest_run) return isActiveRun(projectRun(latest_run));
  return last_sync != null && isActiveSync(last_sync);
}

export function isRunningSync(record: ConnectorRun | SyncFact) {
  return "sync_id" in record
    ? isActiveRun(record) && describeRun(record.status).kind === "running"
    : record.status === "running";
}

export function connectionWait(run: ConnectorRun): ConnectionWait | undefined {
  return run.stages
    .flatMap((stage) => stage.waits ?? [])
    .find(
      (wait): wait is ConnectionWait =>
        wait.kind === "connection" && !wait.ended_at
    );
}

export function historyPriority(record: ConnectorRun | SyncFact) {
  if ("sync_id" in record) {
    if (!isActiveRun(record)) return 3;
    if (connectionWait(record)) return 2;
    return isRunningSync(record) ? 0 : 1;
  }
  if (record.status === "running") return 0;
  return record.status === "pending" ? 1 : 3;
}

export function compareHistory(
  a: ConnectorRun | SyncFact,
  b: ConnectorRun | SyncFact
) {
  const priority = historyPriority(a);
  const difference = priority - historyPriority(b);
  if (difference) return difference;
  const byStart =
    (parseStamp(a.started_at) ?? 0) - (parseStamp(b.started_at) ?? 0);
  return priority === 3 ? -byStart : byStart;
}

const isQueuedRun = (run: ConnectorRun) =>
  isActiveRun(run) && describeRun(run.status).kind === "queued";

const isWaitingToStart = (run: ConnectorRun) =>
  isQueuedRun(run) &&
  !firstStageStart(run.stages) &&
  !hasUnobservedBronze(run.stages);

export function describeQueued(
  { latest_run, last_sync }: Pick<ConnectorHealth, "latest_run" | "last_sync">,
  asOf: string
): string | null {
  const run = latest_run && projectRun(latest_run);
  if (run ? !isQueuedRun(run) : last_sync?.status !== "pending") return null;

  const duration = !run
    ? describeDuration(last_sync, asOf).text
    : isWaitingToStart(run)
      ? runDuration(run, asOf)
      : UNMEASURED;
  return duration === UNMEASURED ? i18n.t("connectors.runs.queued") : duration;
}

export function runDuration(run: ConnectorRun, asOf: string): string {
  const active = isActiveRun(run);
  const state = describeRun(run.status);
  if (isWaitingToStart(run)) {
    const duration = formatDuration(elapsedMs(asOf, run.started_at));
    return duration === UNMEASURED
      ? duration
      : i18n.t("connectors.runs.queued_duration", { duration });
  }

  const end =
    run.finished_at ?? (active && state.kind !== "unknown" ? asOf : null);
  let duration = run.duration_ms;
  if (run.stages.length > 0) {
    duration = measuredDuration(run, run.stages, end);
  } else if (active && end && duration == null) {
    duration = elapsedMs(end, run.started_at);
  }

  const text = formatDuration(duration);
  if (!active || text === UNMEASURED) return text;
  return i18n.t("connectors.so_far", { duration: text });
}
