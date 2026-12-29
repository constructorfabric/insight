import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";

import {
  Alert,
  AlertDescription,
  DialogHeader,
  DialogTitle,
} from "@gears-frontx/ui-kit";
import type { ConnectorInstance } from "@/api/connector-instances-client";
import { isNotFound } from "@/api/connectors-client";
import { rowName, type EditableRow } from "@/lib/portal/connector-rows";
import {
  useConnectorCatalog,
  useConnectorInstance,
} from "@/queries/connector-instances";

import { ConnectorForm } from "./connector-form";
import { DialogRead } from "./dialog-read";

export function EditConnector({
  row,
  onSaved,
  onCancel,
  onUnsavedChange,
  onGone,
}: {
  row: EditableRow;
  onSaved: (instance: ConnectorInstance) => void;
  onCancel: () => void;
  onUnsavedChange: (unsaved: boolean) => void;
  onGone: () => void;
}) {
  const { t } = useTranslation();
  const catalog = useConnectorCatalog();
  const instance = useConnectorInstance(row, onGone);
  const entry = catalog.data?.find(({ name }) => name === row.connector);
  const title = t("connectors.manage.edit_title", {
    connector: row.title,
    name: rowName(row),
  });

  if (entry && instance.data)
    return (
      <ConnectorForm
        entry={entry}
        instance={instance.data}
        readAgain={() => instance.refetch()}
        onSaved={onSaved}
        onCancel={onCancel}
        onUnsavedChange={onUnsavedChange}
      />
    );

  if (isNotFound(instance.error))
    return (
      <>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
        </DialogHeader>
        <div>
          <Alert variant="destructive">
            <TriangleAlert />
            <AlertDescription>
              {t("connectors.manage.errors.removed")}
            </AlertDescription>
          </Alert>
        </div>
      </>
    );

  return (
    <DialogRead
      title={title}
      failed={
        (instance.isError && !instance.data) || (!catalog.isPending && !entry)
      }
      onRetry={() => {
        if (!entry) void catalog.refetch();
        if (!instance.data) void instance.refetch();
      }}
    />
  );
}
