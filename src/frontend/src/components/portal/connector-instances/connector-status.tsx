import { useTranslation } from "react-i18next";

import { Badge, type BadgeProps } from "@gears-frontx/ui-kit";
import type { InstanceStatus } from "@/api/connector-health-client";
import { UNMEASURED } from "@/lib/portal/connector-health";
import { cn } from "@/lib/utils";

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

  return (
    <div className="flex flex-col items-start gap-1">
      <Badge variant={STATUS_BADGE[status.state]} dot>
        {t(`connectors.status.${status.state}`)}
      </Badge>
      {status.state === "failing" && (
        <p
          className={cn(
            "text-xs whitespace-normal text-destructive",
            clamped && "line-clamp-2"
          )}
          title={clamped ? status.reason : undefined}
        >
          {status.reason}
        </p>
      )}
      {status.state === "paused" && (
        <p
          className={cn(
            "text-xs whitespace-normal text-muted-foreground",
            clamped && "line-clamp-2"
          )}
          title={
            clamped ? t(`connectors.status.cause.${status.cause}`) : undefined
          }
        >
          {t(`connectors.status.cause.${status.cause}`)}
        </p>
      )}
    </div>
  );
}
