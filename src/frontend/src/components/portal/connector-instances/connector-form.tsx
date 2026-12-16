import { TriangleAlert } from "lucide-react";
import { useId, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";

import {
  Alert,
  AlertDescription,
  Button,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Field,
  FieldError,
  FieldGroup,
  FieldLabel,
  Input,
} from "@gears-frontx/ui-kit";
import type {
  CatalogEntry,
  ConnectorInstance,
} from "@/api/connector-instances-client";
import {
  createFields,
  initialDrafts,
  limitProblems,
  orderedFields,
  patchFields,
  refusalText,
  saveRefusal,
  type SaveRefusal,
} from "@/lib/portal/connector-form";
import {
  useSaveConnectorInstance,
  type InstanceWrite,
} from "@/queries/connector-instances";

import { ConnectorField } from "./connector-field";
import { InstanceStateBadge } from "./instance-state";

export function ConnectorForm({
  entry,
  instance,
  onSaved,
  onCancel,
}: {
  entry: CatalogEntry;
  instance?: ConnectorInstance;
  onSaved: () => void;
  onCancel: () => void;
}) {
  const { t } = useTranslation();
  const formId = useId();
  const save = useSaveConnectorInstance();
  const [initial] = useState(() => initialDrafts(entry, instance));
  const [drafts, setDrafts] = useState(initial);
  const [name, setName] = useState(instance?.display_name ?? "");
  const [refusal, setRefusal] = useState<SaveRefusal | null>(null);
  const problems = refusal?.kind === "fields" ? refusal.problems : {};
  const general = refusal && refusalText(t, refusal);
  const bundledLines = entry.bundled_connectors
    .map((bundled) =>
      t(`connectors.manage.bundled.${bundled}`, { defaultValue: "" })
    )
    .filter((line) => line !== "");

  function submit(event: FormEvent) {
    event.preventDefault();
    const limits = limitProblems(t, entry, drafts);
    if (Object.keys(limits).length > 0) {
      setRefusal({ kind: "fields", problems: limits });
      return;
    }
    setRefusal(null);
    const displayName = name.trim();
    const write: InstanceWrite = instance
      ? {
          kind: "change",
          instance,
          body: {
            ...(displayName === instance.display_name
              ? {}
              : { display_name: displayName }),
            fields: patchFields(entry, initial, drafts),
          },
        }
      : {
          kind: "create",
          body: {
            connector: entry.name,
            display_name: displayName,
            fields: createFields(entry, drafts),
          },
        };
    const keys = new Set([
      "display_name",
      ...entry.fields.map((field) => field.key),
    ]);
    save.mutate(write, {
      onSuccess: onSaved,
      onError: (error) => setRefusal(saveRefusal(error, keys)),
    });
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>
          {instance
            ? t("connectors.manage.edit_title", {
                connector: entry.title,
                name: instance.display_name,
              })
            : t("connectors.manage.add_title", { connector: entry.title })}
        </DialogTitle>
        {instance && <InstanceStateBadge instance={instance} />}
        {bundledLines.map((line) => (
          <DialogDescription key={line}>{line}</DialogDescription>
        ))}
      </DialogHeader>
      <form
        id={formId}
        noValidate
        onSubmit={submit}
        className="max-h-[60vh] overflow-y-auto"
      >
        <FieldGroup>
          <Field data-invalid={problems.display_name ? true : undefined}>
            <FieldLabel htmlFor={`${formId}-name`}>
              {t("connectors.manage.name")}
              <span aria-hidden="true">*</span>
            </FieldLabel>
            <Input
              id={`${formId}-name`}
              autoFocus
              required
              aria-invalid={problems.display_name ? true : undefined}
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
            {problems.display_name && (
              <FieldError>{problems.display_name}</FieldError>
            )}
          </Field>
          {orderedFields(entry).map((field) => (
            <ConnectorField
              key={field.key}
              field={field}
              draft={drafts[field.key]}
              problem={problems[field.key]}
              onChange={(next) =>
                setDrafts((current) => ({ ...current, [field.key]: next }))
              }
            />
          ))}
        </FieldGroup>
      </form>
      {general && (
        <Alert variant="destructive">
          <TriangleAlert />
          <AlertDescription>{general}</AlertDescription>
        </Alert>
      )}
      <DialogFooter>
        <Button
          type="button"
          variant="ghost"
          onClick={onCancel}
          disabled={save.isPending}
        >
          {t("common.actions.cancel")}
        </Button>
        <Button type="submit" form={formId} loading={save.isPending}>
          {t("common.actions.save")}
        </Button>
      </DialogFooter>
    </>
  );
}
