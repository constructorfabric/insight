import { Ellipsis } from "lucide-react";
import { useTranslation } from "react-i18next";

import {
  Button,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@gears-frontx/ui-kit";
import type { ConnectorHealth } from "@/api/connector-health-client";
import { isEditable, rowLabel } from "@/lib/portal/connector-rows";

export function ConnectorRowMenu({
  row,
  onEdit,
  onRemove,
}: {
  row: ConnectorHealth;
  onEdit: () => void;
  onRemove: () => void;
}) {
  const { t } = useTranslation();
  if (!isEditable(row)) return null;

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            type="button"
            variant="ghost"
            size="sm"
            icon={<Ellipsis />}
            aria-label={t("connectors.manage.more", { name: rowLabel(row) })}
          />
        }
      />
      <DropdownMenuContent align="end" className="w-max">
        <DropdownMenuItem onClick={onEdit}>
          {t("common.actions.edit")}
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem variant="destructive" onClick={onRemove}>
          {t("connectors.manage.remove")}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
