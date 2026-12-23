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
    <div className="flex min-w-0 flex-wrap gap-x-1.5 text-xs text-muted-foreground">
      <span>{t("connectors.schedule.next")}</span>
      <ol className="flex min-w-0 flex-wrap gap-x-1.5">
        {runs.map((run) => (
          <li
            key={run.toISOString()}
            className="max-w-full min-w-0 not-last:after:ml-1.5 not-last:after:content-['·']"
          >
            <ConnectorScheduleTooltip
              lines={[scheduleTime(run), relativeScheduleTime(run, now)]}
            >
              <time dateTime={run.toISOString()} className="tabular-nums">
                {shortScheduleTime(run, now)}
              </time>
            </ConnectorScheduleTooltip>
          </li>
        ))}
      </ol>
    </div>
  );
}
