import { Ellipsis } from "lucide-react";
import { useTranslation } from "react-i18next";

import {
  Button,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
  toast,
} from "@gears-frontx/ui-kit";
import { refusalSentence } from "@/api/connectors-client";
import {
  rowLabel,
  type ConnectorRow,
  type OfferedActions,
} from "@/lib/portal/connector-rows";
import { useConnectorScheduleSuspension } from "@/queries/connector-health";

export function ConnectorRowMenu({
  row,
  offered,
  onEdit,
  onRemove,
}: {
  row: ConnectorRow;
  offered: OfferedActions;
  onEdit: () => void;
  onRemove: () => void;
}) {
  const { t } = useTranslation();
  const pause = useConnectorScheduleSuspension(row);
  const { edit, remove, suspension } = offered;
  if (!edit && !suspension && !remove) return null;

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
        {edit && (
          <DropdownMenuItem onClick={onEdit}>
            {t("common.actions.edit")}
          </DropdownMenuItem>
        )}
        {suspension && (
          <DropdownMenuItem
            disabled={pause.isPending}
            onClick={() =>
              pause.mutate(
                { suspended: suspension === "pause" },
                {
                  onError: (error) =>
                    toast.add({
                      type: "error",
                      title:
                        refusalSentence(error) ??
                        t("connectors.manage.errors.pause_failed"),
                    }),
                }
              )
            }
          >
            {t(`connectors.schedule.${suspension}`)}
          </DropdownMenuItem>
        )}
        {remove && (
          <>
            {(edit || suspension) && <DropdownMenuSeparator />}
            <DropdownMenuItem variant="destructive" onClick={onRemove}>
              {t("connectors.manage.remove")}
            </DropdownMenuItem>
          </>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
