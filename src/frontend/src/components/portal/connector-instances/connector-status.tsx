import { useTranslation } from "react-i18next";

import { Badge, type BadgeProps } from "@gears-frontx/ui-kit";
import type { InstanceStatus } from "@/api/connector-health-client";
import { UNMEASURED } from "@/lib/portal/connector-health";

const STATUS_BADGE = {
  checking: "secondary",
  working: "success",
  failing: "danger",
  paused: "warning",
} as const satisfies Record<InstanceStatus["state"], BadgeProps["variant"]>;

export function ConnectorStatus({
  status,
}: {
  status: InstanceStatus | null | undefined;
}) {
  const { t } = useTranslation();
  if (!status) return UNMEASURED;

  return (
    <div className="flex flex-col items-start gap-1">
      <Badge variant={STATUS_BADGE[status.state]} dot>
        {t(`connectors.status.${status.state}`)}
      </Badge>
      {status.state === "failing" && (
        <p className="text-xs whitespace-normal text-destructive">
          {status.reason}
        </p>
      )}
      {status.state === "paused" && (
        <p className="text-xs whitespace-normal text-muted-foreground">
          {t(`connectors.status.cause.${status.cause}`)}
        </p>
      )}
    </div>
  );
}
