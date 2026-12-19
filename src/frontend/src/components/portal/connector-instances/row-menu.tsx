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
import type { CatalogEntry } from "@/api/connector-instances-client";
import { refusalSentence } from "@/api/connectors-client";
import { canEdit, type ConnectorRow } from "@/lib/portal/connector-rows";
import { useConnectorScheduleSuspension } from "@/queries/connector-health";

export function ConnectorRowMenu({
  row,
  entry,
  onEdit,
  onRemove,
}: {
  row: ConnectorRow;
  entry: CatalogEntry | undefined;
  onEdit: () => void;
  onRemove: () => void;
}) {
  const { t } = useTranslation();
  const pause = useConnectorScheduleSuspension(row);
  const pauses = row.actions?.includes("pause") === true;
  const resumes = row.actions?.includes("resume") === true;
  const editable = row.instance !== null && !row.instance.read_only;
  const edits = canEdit(row, entry);
  if (!pauses && !resumes && !editable) return null;

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            type="button"
            variant="ghost"
            size="sm"
            icon={<Ellipsis />}
            aria-label={t("connectors.manage.more", {
              name: `${row.title} · ${row.name}`,
            })}
          />
        }
      />
      <DropdownMenuContent align="end" className="w-max">
        {edits && (
          <DropdownMenuItem onClick={onEdit}>
            {t("common.actions.edit")}
          </DropdownMenuItem>
        )}
        {(pauses || resumes) && (
          <DropdownMenuItem
            disabled={pause.isPending}
            onClick={() =>
              pause.mutate(
                { suspended: pauses },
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
            {t(
              pauses
                ? "connectors.schedule.pause"
                : "connectors.schedule.resume"
            )}
          </DropdownMenuItem>
        )}
        {editable && (
          <>
            {(edits || pauses || resumes) && <DropdownMenuSeparator />}
            <DropdownMenuItem variant="destructive" onClick={onRemove}>
              {t("connectors.manage.remove")}
            </DropdownMenuItem>
          </>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
