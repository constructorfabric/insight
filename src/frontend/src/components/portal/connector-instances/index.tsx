import { useEffect, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";

import { Dialog, DialogContent, toast } from "@gears-frontx/ui-kit";
import type { ConnectorInstanceRef } from "@/api/connector-health-client";
import type {
  CatalogEntry,
  ConnectorInstance,
} from "@/api/connector-instances-client";
import { ConfirmDialog } from "@/components/confirm-dialog";
import { changedByOthers, saveRefusal } from "@/lib/portal/connector-form";
import {
  bundledTitles,
  rowAfterRemoval,
  rowId,
  type ConnectorRow,
} from "@/lib/portal/connector-rows";
import {
  sameInstance,
  useConnectorInstances,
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

type FocusTarget = "opener" | "add" | ConnectorInstanceRef;

export function ConnectorDialogs({
  dialog,
  catalog,
  rows,
  addButton,
  onChange,
}: {
  dialog: ConnectorDialog;
  catalog: readonly CatalogEntry[];
  rows: readonly ConnectorRow[];
  addButton: RefObject<HTMLButtonElement | null>;
  onChange: (dialog: ConnectorDialog) => void;
}) {
  const { t } = useTranslation();
  const remove = useRemoveConnectorInstance();
  const instances = useConnectorInstances();
  const saving = useConnectorInstanceSaving();
  const [unsaved, setUnsaved] = useState(false);
  const [discarding, setDiscarding] = useState(false);
  const [shown, setShown] = useState(dialog);
  if (dialog.kind !== "closed" && dialog !== shown) setShown(dialog);
  const focusOnClose = useRef<FocusTarget>("opener");
  const empty = rows.length === 0;

  useEffect(() => {
    if (empty && focusOnClose.current === "add") addButton.current?.focus();
  }, [empty, addButton]);

  const bundled = new Set(
    catalog.flatMap((entry) => entry.bundled_connectors.map(({ name }) => name))
  );
  const addable = catalog.filter((entry) => !bundled.has(entry.name));
  const refusal = remove.error && saveRefusal(t, remove.error, null, "remove");
  const removing =
    remove.isPending || (changedByOthers(remove.error) && instances.isFetching);
  const removedToo =
    dialog.kind === "remove"
      ? bundledTitles(
          catalog.find(({ name }) => name === dialog.instance.connector)
        )
      : null;

  function close(focus: FocusTarget = "opener") {
    const adds =
      dialog.kind === "pick" || (dialog.kind === "form" && !dialog.instance);
    focusOnClose.current = focus === "opener" && adds ? "add" : focus;
    remove.reset();
    setDiscarding(false);
    onChange({ kind: "closed" });
  }

  function leaveForm() {
    if (unsaved) setDiscarding(true);
    else close();
  }

  function returnFocus() {
    const target = focusOnClose.current;
    if (target === "opener") return true;
    const row =
      target === "add" ? null : document.getElementById(rowId(target));
    row?.scrollIntoView?.({ block: "nearest" });
    return row ?? addButton.current;
  }

  async function reload(instance: ConnectorInstance, title: string) {
    const { data, isError } = await instances.refetch();
    if (isError) return;
    const latest = data?.find((row) => sameInstance(row, instance));
    if (latest) onChange({ kind: "remove", instance: latest, title });
    else close();
  }

  function saved(instance: ConnectorInstance) {
    close(instance);
    toast.add(
      instance.status.state === "checking"
        ? { type: "info", title: t("connectors.manage.saved_checking") }
        : { type: "success", title: t("connectors.manage.saved") }
    );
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
        <DialogContent
          className="sm:max-w-lg"
          showCloseButton={!saving}
          finalFocus={returnFocus}
        >
          {shown.kind === "pick" && (
            <ConnectorPicker
              catalog={addable}
              onPick={(entry) => onChange({ kind: "form", entry })}
            />
          )}
          {shown.kind === "form" && (
            <ConnectorForm
              key={`${shown.entry.name}/${shown.instance?.source_id ?? ""}`}
              entry={shown.entry}
              instance={shown.instance}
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
          confirmLabel={t("connectors.manage.discard")}
          cancelLabel={t("connectors.manage.keep_editing")}
          destructive
          isPending={false}
          onConfirm={() => close()}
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
          description={
            removedToo?.count
              ? t("connectors.manage.removes_too", removedToo)
              : t("connectors.manage.remove_description")
          }
          confirmLabel={t("connectors.manage.remove")}
          destructive
          isPending={removing}
          finalFocus={returnFocus}
          error={
            refusal && !removing
              ? refusal.kind === "message"
                ? refusal.text
                : t("connectors.manage.errors.remove_stale")
              : null
          }
          onConfirm={() =>
            remove.mutate(dialog.instance, {
              onError: (error) => {
                if (changedByOthers(error))
                  void reload(dialog.instance, dialog.title);
              },
              onSuccess: () => {
                close(rowAfterRemoval(rows, dialog.instance) ?? "add");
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
