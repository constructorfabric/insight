import { Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import {
  Button,
  Dialog,
  DialogContent,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  toast,
} from "@gears-frontx/ui-kit";
import type {
  CatalogEntry,
  ConnectorInstance,
} from "@/api/connector-instances-client";
import { ConfirmDialog } from "@/components/confirm-dialog";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { ComingSoon } from "@/components/widgets/coming-soon";
import { refusalText, saveRefusal } from "@/lib/portal/connector-form";
import {
  useConnectorCatalog,
  useConnectorInstanceSaving,
  useConnectorInstances,
  useRemoveConnectorInstance,
} from "@/queries/connector-instances";

import { ConnectorForm } from "./connector-form";
import { ConnectorPicker } from "./connector-picker";
import { InstanceStateBadge } from "./instance-state";

type Open =
  | { kind: "closed" }
  | { kind: "pick" }
  | { kind: "form"; entry: CatalogEntry; instance?: ConnectorInstance }
  | { kind: "remove"; instance: ConnectorInstance; title: string };

const NO_FIELDS: ReadonlySet<string> = new Set();

export function ConnectorInstances() {
  const { t } = useTranslation();
  const instances = useConnectorInstances();
  const catalog = useConnectorCatalog();
  const remove = useRemoveConnectorInstance();
  const saving = useConnectorInstanceSaving();
  const [open, setOpen] = useState<Open>({ kind: "closed" });
  const close = () => {
    remove.reset();
    setOpen({ kind: "closed" });
  };

  const entries = catalog.data ?? [];
  const entryOf = (name: string) =>
    entries.find((entry) => entry.name === name);
  const listed = instances.data ?? [];
  const bundled = new Set([
    ...entries.flatMap((entry) => entry.bundled_connectors),
    ...listed.flatMap((row) => row.bundled),
  ]);
  const addable = entries.filter((entry) => !bundled.has(entry.name));
  const rows = listed.filter((row) => !bundled.has(row.connector));
  const removeRefusal = remove.error && saveRefusal(remove.error, NO_FIELDS);
  const removal =
    removeRefusal &&
    (removeRefusal.kind === "failed"
      ? t("connectors.manage.remove_failed")
      : refusalText(t, removeRefusal));

  function saved() {
    close();
    toast.add({
      type: "success",
      title: t("connectors.manage.saved"),
      description: t("connectors.manage.saved_detail"),
    });
  }

  return (
    <section
      aria-labelledby="connector-instances-title"
      className="flex flex-col gap-2"
    >
      <div className="flex items-center justify-between gap-2">
        <h2 id="connector-instances-title" className="text-sm font-semibold">
          {t("connectors.manage.title")}
        </h2>
        <Button
          size="sm"
          icon={<Plus />}
          disabled={!catalog.isSuccess}
          onClick={() => setOpen({ kind: "pick" })}
        >
          {t("connectors.manage.add")}
        </Button>
      </div>
      {catalog.isError && (
        <p role="alert" className="text-sm text-destructive">
          {t("connectors.manage.catalog_failed")}
        </p>
      )}

      {instances.isPending ? (
        <CenteredSpinner className="min-h-24" />
      ) : instances.isError ? (
        <ComingSoon
          variant="card"
          state="error"
          label={t("connectors.manage.list_failed")}
          onRetry={() => void instances.refetch()}
        />
      ) : rows.length === 0 ? (
        <div className="rounded-lg border p-6 text-sm text-muted-foreground">
          {t("connectors.manage.empty")}
        </div>
      ) : (
        <div className="overflow-x-auto rounded-lg border">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>{t("connectors.connector")}</TableHead>
                <TableHead>{t("connectors.state")}</TableHead>
                <TableHead className="text-right">
                  {t("connectors.actions.column")}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((row) => {
                const entry = entryOf(row.connector);
                const title = entry?.title ?? row.connector;
                return (
                  <TableRow key={`${row.connector}/${row.source_id}`}>
                    <TableCell>
                      <div className="font-medium">{title}</div>
                      <div className="text-xs text-muted-foreground">
                        {row.display_name}
                      </div>
                    </TableCell>
                    <TableCell>
                      <InstanceStateBadge instance={row} />
                    </TableCell>
                    <TableCell className="text-right">
                      {row.read_only ? (
                        <span className="text-xs text-muted-foreground">
                          {t("connectors.manage.operator_managed")}
                        </span>
                      ) : (
                        <div className="flex justify-end gap-1">
                          {entry?.ui_supported && (
                            <Button
                              size="sm"
                              variant={
                                row.state === "failing" ? "outline" : "ghost"
                              }
                              onClick={() =>
                                setOpen({ kind: "form", entry, instance: row })
                              }
                            >
                              {t(
                                row.state === "failing"
                                  ? "connectors.manage.fix"
                                  : "common.actions.edit"
                              )}
                            </Button>
                          )}
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() =>
                              setOpen({ kind: "remove", instance: row, title })
                            }
                          >
                            {t("connectors.manage.remove")}
                          </Button>
                        </div>
                      )}
                    </TableCell>
                  </TableRow>
                );
              })}
            </TableBody>
          </Table>
        </div>
      )}

      <Dialog
        open={open.kind === "pick" || open.kind === "form"}
        onOpenChange={(next) => {
          if (!next && !saving) close();
        }}
      >
        <DialogContent className="sm:max-w-lg" showCloseButton={!saving}>
          {open.kind === "pick" && (
            <ConnectorPicker
              catalog={addable}
              onPick={(entry) => setOpen({ kind: "form", entry })}
            />
          )}
          {open.kind === "form" && (
            <ConnectorForm
              entry={open.entry}
              instance={open.instance}
              onSaved={saved}
              onCancel={close}
            />
          )}
        </DialogContent>
      </Dialog>

      {open.kind === "remove" && (
        <ConfirmDialog
          open
          onOpenChange={(next) => {
            if (!next) close();
          }}
          title={t("connectors.manage.remove_title", {
            connector: open.title,
            name: open.instance.display_name,
          })}
          description={t("connectors.manage.remove_description")}
          confirmLabel={t("connectors.manage.remove")}
          destructive
          isPending={remove.isPending}
          error={removal}
          onConfirm={() => remove.mutate(open.instance, { onSuccess: close })}
        />
      )}
    </section>
  );
}
