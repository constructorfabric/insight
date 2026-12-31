import { useTranslation } from "react-i18next";
import { ConnectorScheduleTooltip } from "./connector-schedule-tooltip";
import { UNMEASURED } from "@/lib/portal/connector-health";
import {
  relativeScheduleTime,
  scheduleRuns,
  scheduleTime,
  shortScheduleTime,
} from "@/lib/portal/connector-schedule-time";

export function ConnectorScheduleRuns({
  crons,
  timezone = "UTC",
  suspended = false,
  confirmed = true,
  preview = false,
}: {
  crons: string[];
  timezone?: string;
  suspended?: boolean;
  confirmed?: boolean;
  preview?: boolean;
}) {
  const { t } = useTranslation();
  const now = new Date();
  const runs =
    suspended || !confirmed ? [] : scheduleRuns(crons, timezone, now);
  if (suspended)
    return (
      <span className="text-xs text-muted-foreground">
        {t("connectors.suspended")}
      </span>
    );
  if (confirmed && !runs.length) return null;
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-2 text-xs">
      <span className="text-muted-foreground">
        {preview
          ? t("connectors.editor.proposed_runs_utc")
          : t("connectors.schedule.next_utc")}
      </span>
      {!confirmed && UNMEASURED}
      <ol className="flex min-w-0 flex-wrap gap-2">
        {runs.map((run) => (
          <li key={run.toISOString()} className="max-w-full min-w-0">
            <ConnectorScheduleTooltip
              lines={[scheduleTime(run), relativeScheduleTime(run, now)]}
            >
              <time
                dateTime={run.toISOString()}
                className="rounded-md border px-2 py-1 tabular-nums"
              >
                {shortScheduleTime(run, now)}
              </time>
            </ConnectorScheduleTooltip>
          </li>
        ))}
      </ol>
    </div>
  );
}
