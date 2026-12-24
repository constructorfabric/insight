import i18n from "@/i18n";

import type {
  ConnectorSchedule,
  InstanceStatus,
  ScheduleOrigin,
} from "@/api/connector-health-client";
import { pausedByOthers } from "./connector-health";
import { lowerFirst, scheduleWords } from "./connector-schedule-editor";
import { scheduleRuns, scheduleTime } from "./connector-schedule-time";

export function describeCrons(crons: string[]): string {
  return scheduleWords(crons) ?? i18n.t("connectors.schedule.custom");
}

export function inheritedScheduleSentence(origin: ScheduleOrigin): string {
  return i18n.t(`connectors.schedule.deployment_inherited.${origin}`);
}

export function deploymentScheduleAvailability(
  nextCheck?: string | null,
  format: (value: string) => string = scheduleTime
) {
  return nextCheck
    ? i18n.t("connectors.schedule.shown_after", {
        time: format(nextCheck),
      })
    : i18n.t("connectors.schedule.deployment_unrecorded");
}

export function scheduleStartHint(
  schedule: ConnectorSchedule,
  format: (value: string) => string = scheduleTime,
  instance?: InstanceStatus | null
) {
  if (pausedByOthers(instance))
    return i18n.t("connectors.schedule.starts_on_resume");
  if (schedule.pending_reason === "awaiting_reconcile")
    return deploymentScheduleAvailability(schedule.next_reconcile_at, format);
  return schedule.next_reconcile_at
    ? i18n.t("connectors.schedule.starts_by", {
        time: format(schedule.next_reconcile_at),
      })
    : i18n.t("connectors.schedule.next_pass");
}

export function scheduleUntilThen(live: ConnectorSchedule["live"]) {
  if (!live) return i18n.t("connectors.schedule.no_job_until_then");
  const words = lowerFirst(describeCrons(live.crons));
  const schedule =
    live.timezone === "UTC"
      ? words
      : i18n.t("connectors.schedule.with_timezone", {
          words,
          timezone: live.timezone ?? i18n.t("connectors.controller_time"),
        });
  return i18n.t("connectors.schedule.until_then", {
    schedule: live.suspended
      ? i18n.t("connectors.schedule_suspended", { timezone: schedule })
      : schedule,
  });
}

export function scheduleIsOverdue(
  schedule: ConnectorSchedule,
  fallbackInterval?: number | null,
  now = new Date()
): boolean {
  const interval = schedule.reconcile_interval_secs ?? fallbackInterval;
  return (
    schedule.status === "pending" &&
    schedule.requested != null &&
    interval != null &&
    interval > 0 &&
    now.getTime() - new Date(schedule.requested.updated_at).getTime() >=
      interval * 2000
  );
}

export function scheduleTransitionMessage(
  schedule: ConnectorSchedule,
  syncs: boolean,
  now = new Date()
): string {
  if (schedule.status !== "applied") return "";
  const live = schedule.live;
  const next =
    syncs && live?.timezone
      ? scheduleRuns(live.crons, live.timezone, now)[0]
      : null;
  return next
    ? i18n.t("connectors.schedule.applied_next", {
        time: scheduleTime(next, now),
      })
    : i18n.t("connectors.schedule.applied_message");
}
