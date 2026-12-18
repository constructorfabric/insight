import { useTranslation } from "react-i18next";
import type { ReactNode } from "react";

import type {
  ConnectorSchedule,
  InstanceStatus,
} from "@/api/connector-health-client";
import { ConnectorScheduleTooltip } from "@/components/portal/connector-schedule-tooltip";
import { Badge } from "@gears-frontx/ui-kit";
import { scheduleStatusView } from "@/lib/portal/connector-schedule-status";
import { scheduleTooltip } from "@/lib/portal/connector-schedule-tooltip";
import { useConnectorScheduleAuthor } from "@/queries/connector-schedule-author";

export function ConnectorScheduleHeader({
  schedule,
  status,
  loading = false,
  children,
}: {
  schedule: ConnectorSchedule | undefined;
  status?: InstanceStatus | null;
  loading?: boolean;
  children?: ReactNode;
}) {
  const { t } = useTranslation();
  const person = useConnectorScheduleAuthor(schedule?.requested?.updated_by);
  const { label, Icon, variant, iconClass } = scheduleStatusView(
    status?.state === "paused" ? "paused" : schedule?.status,
    schedule?.pending_reason,
    status
  );
  const tooltip = scheduleTooltip(schedule, person, status);
  const badge = (
    <Badge variant={variant} title={label} className="max-w-full min-w-0">
      <Icon aria-hidden="true" className={iconClass} />
      <span className="truncate">{label}</span>
    </Badge>
  );
  return (
    <header className="flex min-h-8 min-w-0 flex-wrap items-center gap-2">
      <h3 className="shrink-0 text-sm font-medium">
        {t("connectors.schedule.heading")}
      </h3>
      <div
        data-slot="schedule-header-status"
        className="flex min-w-0 items-center"
        aria-live="polite"
      >
        {loading ? (
          <span className="text-xs text-muted-foreground">
            {t("common.states.loading")}
          </span>
        ) : tooltip.status || tooltip.rows.length ? (
          <ConnectorScheduleTooltip content={tooltip}>
            {badge}
          </ConnectorScheduleTooltip>
        ) : (
          badge
        )}
      </div>
      {children}
    </header>
  );
}
