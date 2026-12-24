import { useTranslation } from "react-i18next";

import { Badge, type BadgeProps } from "@gears-frontx/ui-kit";
import type {
  ConnectorHealth,
  InstanceStatus,
} from "@/api/connector-health-client";
import { UNMEASURED } from "@/lib/portal/connector-health";
import { failureReason } from "@/lib/portal/connector-rows";
import { RunTooltip } from "../connector-run-state";

const STATUS_BADGE = {
  checking: "secondary",
  working: "success",
  failing: "danger",
  paused: "warning",
} as const satisfies Record<InstanceStatus["state"], BadgeProps["variant"]>;

export function ConnectorStatus({ row }: { row: ConnectorHealth }) {
  const { t } = useTranslation();
  const { status } = row;
  if (!status) return UNMEASURED;

  const detail =
    status.state === "paused"
      ? t(`connectors.status.cause.${status.cause}`)
      : failureReason(row);

  return (
    <div className="flex flex-col items-start gap-1">
      <RunTooltip lines={detail ? [detail] : []} propagateClick>
        <Badge variant={STATUS_BADGE[status.state]} dot>
          {t(`connectors.status.${status.state}`)}
        </Badge>
      </RunTooltip>
    </div>
  );
}
