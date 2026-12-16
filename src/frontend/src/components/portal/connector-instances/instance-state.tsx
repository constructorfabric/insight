import { useTranslation } from "react-i18next";

import { Badge } from "@gears-frontx/ui-kit";
import type {
  ConnectorInstance,
  InstanceState,
} from "@/api/connector-instances-client";

const STATE_BADGE = {
  pending: "secondary",
  configured: "success",
  failing: "danger",
} as const satisfies Record<InstanceState, string>;

export function InstanceStateBadge({
  instance,
}: {
  instance: Pick<ConnectorInstance, "state" | "reason">;
}) {
  const { t } = useTranslation();

  return (
    <div className="flex flex-col items-start gap-1">
      <Badge variant={STATE_BADGE[instance.state]} dot>
        {t(`connectors.manage.state.${instance.state}`)}
      </Badge>
      {instance.state === "failing" && instance.reason && (
        <p className="text-xs whitespace-normal text-destructive">
          {instance.reason}
        </p>
      )}
    </div>
  );
}
