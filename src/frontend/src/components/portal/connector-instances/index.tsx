import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Dialog, DialogContent, toast } from "@gears-frontx/ui-kit";
import type {
  CatalogEntry,
  ConnectorInstance,
} from "@/api/connector-instances-client";
import { ConfirmDialog } from "@/components/confirm-dialog";
import { saveRefusal } from "@/lib/portal/connector-form";
import { bundledTitles } from "@/lib/portal/connector-rows";
import {
  useConnectorInstanceSaving,
  useRemoveConnectorInstance,
} from "@/queries/connector-instances";

import { ConnectorForm } from "./connector-form";
import { ConnectorPicker } from "./connector-picker";

export type ConnectorDialog =
  | { kind: "closed" }
  | { kind: "pick" }
  | { kind: "form"; entry: CatalogEntry; instance?: ConnectorInstance }
  | { kind: "remove"; instance: ConnectorInstance; title: string };

const NO_FIELDS: ReadonlySet<string> = new Set();

export function ConnectorDialogs({
  dialog,
  catalog,
  onChange,
}: {
  dialog: ConnectorDialog;
  catalog: readonly CatalogEntry[];
  onChange: (dialog: ConnectorDialog) => void;
}) {
  const { t } = useTranslation();
  const remove = useRemoveConnectorInstance();
  const saving = useConnectorInstanceSaving();
  const [unsaved, setUnsaved] = useState(false);
  const [discarding, setDiscarding] = useState(false);
  const bundled = new Set(
    catalog.flatMap((entry) => entry.bundled_connectors.map(({ name }) => name))
  );
  const addable = catalog.filter((entry) => !bundled.has(entry.name));
  const refusal =
    remove.error && saveRefusal(t, remove.error, NO_FIELDS, "remove");
  const removedToo =
    dialog.kind === "remove"
      ? bundledTitles(
          catalog.find(({ name }) => name === dialog.instance.connector)
        )
      : null;

  function close() {
    remove.reset();
    setDiscarding(false);
    onChange({ kind: "closed" });
  }

  function leaveForm() {
    if (unsaved) setDiscarding(true);
    else close();
  }

  function saved() {
    close();
    toast.add({
      type: "info",
      title: t("connectors.manage.saved"),
      description: t("connectors.manage.saved_detail"),
    });
  }

  return (
    <>
      <Dialog
        open={dialog.kind === "pick" || dialog.kind === "form"}
        disablePointerDismissal={unsaved}
        onOpenChange={(next) => {
          if (!next && !saving) leaveForm();
        }}
      >
        <DialogContent className="sm:max-w-lg" showCloseButton={!saving}>
          {dialog.kind === "pick" && (
            <ConnectorPicker
              catalog={addable}
              onPick={(entry) => onChange({ kind: "form", entry })}
            />
          )}
          {dialog.kind === "form" && (
            <ConnectorForm
              entry={dialog.entry}
              instance={dialog.instance}
              onSaved={saved}
              onCancel={leaveForm}
              onUnsavedChange={setUnsaved}
            />
          )}
        </DialogContent>
        <ConfirmDialog
          open={discarding}
          onOpenChange={setDiscarding}
          title={t("connectors.manage.discard_title")}
          description={t("connectors.manage.discard_description")}
          confirmLabel={t("connectors.manage.discard")}
          destructive
          isPending={false}
          onConfirm={close}
        />
      </Dialog>

      {dialog.kind === "remove" && (
        <ConfirmDialog
          open
          onOpenChange={(next) => {
            if (!next) close();
          }}
          title={t("connectors.manage.remove_title", {
            connector: dialog.title,
            name: dialog.instance.display_name,
          })}
          description={[
            t("connectors.manage.remove_description"),
            removedToo?.count
              ? t("connectors.manage.removes_too", removedToo)
              : null,
          ]
            .filter(Boolean)
            .join(" ")}
          confirmLabel={t("connectors.manage.remove")}
          destructive
          isPending={remove.isPending}
          error={
            refusal &&
            (refusal.kind === "message"
              ? refusal.text
              : t("connectors.manage.errors.remove_stale"))
          }
          onConfirm={() =>
            remove.mutate(dialog.instance, {
              onSuccess: () => {
                close();
                toast.add({
                  type: "success",
                  title: t("connectors.manage.removed", {
                    connector: dialog.title,
                    name: dialog.instance.display_name,
                  }),
                });
              },
            })
          }
        />
      )}
    </>
  );
}
