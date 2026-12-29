import { useEffect, type ComponentProps } from "react";
import { useTranslation } from "react-i18next";

import { toast } from "@gears-frontx/ui-kit";
import type { ConnectorHealth } from "@/api/connector-health-client";
import { isNotFound } from "@/api/connectors-client";
import { ConfirmDialog } from "@/components/confirm-dialog";
import { ComingSoon } from "@/components/widgets/coming-soon";
import { changedByOthers, saveRefusal } from "@/lib/portal/connector-form";
import {
  includedRows,
  rowName,
  titleList,
  type EditableRow,
} from "@/lib/portal/connector-rows";
import {
  useConnectorInstance,
  useRemoveConnectorInstance,
} from "@/queries/connector-instances";

export function RemoveConnector({
  row,
  rows,
  finalFocus,
  onClose,
  onGone,
  onRemoved,
}: {
  row: EditableRow;
  rows: readonly ConnectorHealth[];
  finalFocus: ComponentProps<typeof ConfirmDialog>["finalFocus"];
  onClose: () => void;
  onGone: () => void;
  onRemoved: () => void;
}) {
  const { t } = useTranslation();
  const instance = useConnectorInstance(row);
  const remove = useRemoveConnectorInstance();
  const gone = isNotFound(instance.error);
  const names = { connector: row.title, name: rowName(row) };
  const removedToo = titleList(
    includedRows(rows, row).map(({ title }) => title)
  );
  const refusal = remove.error && saveRefusal(t, remove.error, null, "remove");
  const removing =
    remove.isPending || (changedByOthers(remove.error) && instance.isFetching);

  useEffect(() => {
    if (gone) onGone();
  }, [gone, onGone]);

  return (
    <ConfirmDialog
      open
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
      title={t("connectors.manage.remove_title", names)}
      description={
        removedToo.count
          ? t("connectors.manage.removes_too", removedToo)
          : t("connectors.manage.remove_description")
      }
      confirmLabel={t("connectors.manage.remove")}
      destructive
      isPending={removing}
      confirmDisabled={!instance.data}
      finalFocus={finalFocus}
      error={
        refusal && !removing
          ? refusal.kind === "message"
            ? refusal.text
            : t("connectors.manage.errors.remove_stale")
          : null
      }
      onConfirm={() => {
        if (!instance.data) return;
        remove.mutate(instance.data, {
          onError: (error) => {
            if (changedByOthers(error)) void instance.refetch();
          },
          onSuccess: () => {
            onRemoved();
            toast.add({
              type: "success",
              title: t("connectors.manage.removed", names),
            });
          },
        });
      }}
    >
      {instance.isError && !instance.data && !gone && (
        <ComingSoon
          variant="card"
          state="error"
          onRetry={() => instance.refetch()}
        />
      )}
    </ConfirmDialog>
  );
}
