import { useTranslation } from "react-i18next";

import { Badge, type BadgeProps } from "@gears-frontx/ui-kit";
import type { InstanceStatus } from "@/api/connector-health-client";
import { UNMEASURED } from "@/lib/portal/connector-health";
import { cn } from "@/lib/utils";
import { RunTooltip } from "../connector-run-state";

const STATUS_BADGE = {
  checking: "secondary",
  working: "success",
  failing: "danger",
  paused: "warning",
} as const satisfies Record<InstanceStatus["state"], BadgeProps["variant"]>;

export function ConnectorStatus({
  status,
  clamped = false,
}: {
  status: InstanceStatus | null | undefined;
  clamped?: boolean;
}) {
  const { t } = useTranslation();
  if (!status) return UNMEASURED;

  const detail =
    status.state === "failing"
      ? status.reason
      : status.state === "paused"
        ? t(`connectors.status.cause.${status.cause}`)
        : null;
  const detailInline = status.state === "failing";

  return (
    <div className="flex flex-col items-start gap-1">
      <RunTooltip lines={detail && !detailInline ? [detail] : []}>
        <Badge variant={STATUS_BADGE[status.state]} dot>
          {t(`connectors.status.${status.state}`)}
        </Badge>
      </RunTooltip>
      {detail && detailInline && (
        <p
          className={cn(
            "text-xs whitespace-normal text-destructive",
            clamped && "line-clamp-2"
          )}
          title={clamped ? detail : undefined}
        >
          {detail}
        </p>
      )}
    </div>
  );
}
