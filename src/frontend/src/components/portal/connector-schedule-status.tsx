import { useTranslation } from "react-i18next";
import { Alert, Button } from "@gears-frontx/ui-kit";

import type {
  ConnectorSchedule,
  InstanceStatus,
} from "@/api/connector-health-client";
import { pausedByOthers } from "@/lib/portal/connector-health";
import {
  scheduleIsOverdue,
  scheduleStartHint,
  scheduleUntilThen,
} from "@/lib/portal/connector-schedule-display";
import { scheduleObservationTime } from "@/lib/portal/connector-schedule-time";

export function ConnectorScheduleStatus({
  schedule,
  status,
  reconcileIntervalSecs,
  onSaveAgain,
  saving,
}: {
  schedule: ConnectorSchedule;
  status: InstanceStatus | null | undefined;
  reconcileIntervalSecs?: number | null;
  onSaveAgain: () => void;
  saving: boolean;
}) {
  const { t } = useTranslation();
  if (schedule.read_error)
    return (
      <p className="text-sm text-warning">
        {t("connectors.schedule.live_unreadable")}
      </p>
    );
  if (schedule.status !== "pending") return null;
  const held = pausedByOthers(status);
  const interval = schedule.reconcile_interval_secs ?? reconcileIntervalSecs;
  return (
    <>
      <p data-slot="schedule-hint" className="text-sm text-muted-foreground">
        <span>
          {scheduleStartHint(schedule, scheduleObservationTime, status)}
        </span>{" "}
        {!held && scheduleUntilThen(schedule.live)}
      </p>
      {!held && interval != null && scheduleIsOverdue(schedule, interval) && (
        <Alert role="alert">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-warning">
              {t("connectors.schedule.overdue", {
                count: Math.ceil(interval / 30),
              })}
            </span>
            {schedule.pending_reason === "different_schedule" && (
              <Button
                type="button"
                size="sm"
                variant="outline"
                loading={saving}
                disabled={saving}
                onClick={onSaveAgain}
              >
                {t("connectors.schedule.overdue_action")}
              </Button>
            )}
          </div>
        </Alert>
      )}
    </>
  );
}
