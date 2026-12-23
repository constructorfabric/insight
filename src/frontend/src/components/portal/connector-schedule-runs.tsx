import { useTranslation } from "react-i18next";
import { ConnectorScheduleTooltip } from "./connector-schedule-tooltip";
import {
  relativeScheduleTime,
  scheduleRuns,
  scheduleTime,
  shortScheduleTime,
} from "@/lib/portal/connector-schedule-time";

export function ConnectorScheduleRuns({
  crons,
  timezone,
}: {
  crons: string[];
  timezone: string;
}) {
  const { t } = useTranslation();
  const now = new Date();
  const runs = scheduleRuns(crons, timezone, now);
  if (!runs.length) return null;
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-2 text-xs">
      <span className="text-muted-foreground">
        {t("connectors.schedule.next")}
      </span>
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
