import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";

import { Dialog, DialogContent, toast } from "@gears-frontx/ui-kit";
import type {
  ConnectorHealth,
  ConnectorInstanceRef,
} from "@/api/connector-health-client";
import type {
  CatalogEntry,
  ConnectorInstance,
} from "@/api/connector-instances-client";
import { ConfirmDialog } from "@/components/confirm-dialog";
import {
  rowAfterRemoval,
  rowId,
  type EditableRow,
} from "@/lib/portal/connector-rows";
import { useConnectorInstanceSaving } from "@/queries/connector-instances";

import { ConnectorForm } from "./connector-form";
import { ConnectorPicker } from "./connector-picker";
import { EditConnector } from "./edit-connector";
import { RemoveConnector } from "./remove-connector";

export type ConnectorDialog =
  | { kind: "closed" }
  | { kind: "pick" }
  | { kind: "add"; entry: CatalogEntry }
  | { kind: "edit"; row: EditableRow }
  | { kind: "remove"; row: EditableRow };

type FocusTarget = "opener" | "add" | ConnectorInstanceRef;

export function ConnectorDialogs({
  dialog,
  rows,
  addButton,
  onChange,
  onRefresh,
}: {
  dialog: ConnectorDialog;
  rows: readonly ConnectorHealth[];
  addButton: RefObject<HTMLButtonElement | null>;
  onChange: (dialog: ConnectorDialog) => void;
  onRefresh: () => void;
}) {
  const { t } = useTranslation();
  const saving = useConnectorInstanceSaving();
  const [unsaved, setUnsaved] = useState(false);
  const [discarding, setDiscarding] = useState(false);
  const [shown, setShown] = useState(dialog);
  if (dialog.kind !== "closed" && dialog !== shown) setShown(dialog);
  const focusOnClose = useRef<FocusTarget>("opener");
  const empty = rows.length === 0;
  const closed = dialog.kind === "closed";

  useEffect(() => {
    if (empty && closed && focusOnClose.current === "add")
      addButton.current?.focus();
  }, [empty, closed, addButton]);

  const adds = dialog.kind === "pick" || dialog.kind === "add";
  const close = useCallback(
    (focus: FocusTarget = "opener") => {
      focusOnClose.current = focus === "opener" && adds ? "add" : focus;
      setDiscarding(false);
      onChange({ kind: "closed" });
    },
    [adds, onChange]
  );
  const closeGone = useCallback(() => {
    onRefresh();
    close("add");
  }, [onRefresh, close]);

  function leaveForm() {
    if (unsaved) setDiscarding(true);
    else close();
  }

  function returnFocus() {
    const target = focusOnClose.current;
    const openerGone =
      "row" in shown && !document.getElementById(rowId(shown.row));
    if (target === "opener" && !openerGone) return true;
    const row =
      typeof target === "string"
        ? null
        : document.getElementById(rowId(target));
    row?.scrollIntoView?.({ block: "nearest" });
    return row ?? addButton.current;
  }

  function saved(instance: ConnectorInstance) {
    close(instance);
    toast.add(
      instance.condition.connection.state === "checking"
        ? { type: "info", title: t("connectors.manage.saved_checking") }
        : { type: "success", title: t("connectors.manage.saved") }
    );
  }

  return (
    <>
      <Dialog
        open={adds || dialog.kind === "edit"}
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
              onPick={(entry) => onChange({ kind: "add", entry })}
            />
          )}
          {shown.kind === "add" && (
            <ConnectorForm
              key={shown.entry.name}
              entry={shown.entry}
              onSaved={saved}
              onCancel={leaveForm}
              onUnsavedChange={setUnsaved}
            />
          )}
          {shown.kind === "edit" && (
            <EditConnector
              key={rowId(shown.row)}
              row={shown.row}
              onSaved={saved}
              onCancel={leaveForm}
              onUnsavedChange={setUnsaved}
              onGone={onRefresh}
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
        <RemoveConnector
          row={dialog.row}
          rows={rows}
          finalFocus={returnFocus}
          onClose={close}
          onGone={closeGone}
          onRemoved={() => close(rowAfterRemoval(rows, dialog.row) ?? "add")}
        />
      )}
    </>
  );
}
