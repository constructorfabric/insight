import type { ConnectorRun } from "@/api/connector-health-client";
import { summarizeRun, type RunTiming } from "./connector-run-timing";
import {
  connectionWait,
  describeRun,
  isTerminalRunStatus,
  queueReason,
  stepFailure,
} from "./connector-runs";

export function describeRunState(
  run: ConnectorRun,
  asOf: string,
  timing?: RunTiming
) {
  const view = describeRun(run.status);
  const current = run.stages.findLast(
    (stage) => !stage.finished_at && !isTerminalRunStatus(stage.status)
  );
  const failure = view.kind === "failed" ? stepFailure(run.stages) : undefined;
  const queue =
    view.kind === "queued"
      ? (timing ?? summarizeRun(run, asOf)).currentQueue
      : undefined;
  const fallbackReasons =
    current?.waits?.filter((wait) => !wait.ended_at).map(queueReason) ?? [];

  return {
    ...view,
    tone: queue?.tone ?? view.tone,
    failure,
    connectionWait: view.kind === "queued" ? connectionWait(run) : undefined,
    queueReasons:
      fallbackReasons.length > 0 ? fallbackReasons : (queue?.reasons ?? []),
  };
}
