import { ChevronDown, TriangleAlert } from "lucide-react";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";

import {
  Alert,
  AlertDescription,
  Button,
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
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
  CatalogField,
  ConnectorInstance,
} from "@/api/connector-instances-client";
import {
  asksSecretsAgain,
  changedByOthers,
  changedFields,
  createFields,
  fieldSections,
  holdsUnsavedInput,
  holdsValue,
  initialDrafts,
  limitProblems,
  patchFields,
  rebaseDrafts,
  requiredProblems,
  saveRefusal,
  secretsAgainProblems,
  shownDrafts,
  type FieldDraft,
  type SaveRefusal,
} from "@/lib/portal/connector-form";
import { settingsFailure } from "@/lib/portal/connector-health";
import { bundledTitles } from "@/lib/portal/connector-rows";
import {
  useConnectorInstances,
  useSaveConnectorInstance,
  type InstanceWrite,
} from "@/queries/connector-instances";

import { ChangedMark, ConnectorField } from "./connector-field";

export function ConnectorForm({
  entry,
  instance,
  onSaved,
  onCancel,
  onUnsavedChange,
}: {
  entry: CatalogEntry;
  instance?: ConnectorInstance;
  onSaved: (instance: ConnectorInstance) => void;
  onCancel: () => void;
  onUnsavedChange: (unsaved: boolean) => void;
}) {
  const { t } = useTranslation();
  const formId = useId();
  const save = useSaveConnectorInstance();
  const instances = useConnectorInstances();
  const [base, setBase] = useState(() => ({
    instance,
    initial: initialDrafts(entry, instance),
    routeChanged: false,
  }));
  const [opened] = useState(base);
  const [changed, setChanged] = useState<ReadonlySet<string>>(new Set());
  const [drafts, setDrafts] = useState(base.initial);
  const [name, setName] = useState(instance?.display_name ?? "");
  const [refusal, setRefusal] = useState<SaveRefusal | null>(null);
  const [edited, setEdited] = useState<ReadonlySet<string>>(new Set());
  const [left, setLeft] = useState<ReadonlySet<string>>(new Set());
  const form = useRef<HTMLFormElement>(null);
  const { required, advanced } = fieldSections(entry);
  const [advancedOpen, setAdvancedOpen] = useState(() =>
    advanced.some((field) => holdsValue(field, base.initial[field.key]))
  );
  const again =
    base.instance !== undefined &&
    (base.routeChanged || asksSecretsAgain(entry, base.initial, drafts));
  const shown = shownDrafts(drafts, again);
  const reentered = (field: CatalogField) => {
    const opened = base.initial[field.key];
    return again && opened.kind === "secret" && opened.set;
  };
  const problems = Object.fromEntries([
    ...Object.entries(limitProblems(t, entry, shown)).filter(([key]) =>
      left.has(key)
    ),
    ...Object.entries(
      refusal?.kind === "fields" ? refusal.problems : {}
    ).filter(([key]) => !edited.has(key)),
  ]);
  const failure = base.instance && settingsFailure(base.instance);
  const includes = bundledTitles(entry);
  const unsaved =
    name !== (base.instance?.display_name ?? "") ||
    holdsUnsavedInput(base.initial, drafts);

  useEffect(() => {
    onUnsavedChange(unsaved);
    return () => onUnsavedChange(false);
  }, [unsaved, onUnsavedChange]);

  useEffect(() => {
    if (refusal?.kind !== "fields") return;
    const invalid = form.current?.querySelector('[data-invalid="true"]');
    invalid
      ?.querySelector<HTMLElement>(
        ':is(input, textarea, button, [tabindex="0"])'
      )
      ?.focus();
    invalid?.scrollIntoView?.({ block: "nearest" });
  }, [refusal]);

  function change(key: string, next: FieldDraft) {
    setEdited((current) => new Set(current).add(key));
    setLeft(
      (current) => new Set([...current].filter((other) => other !== key))
    );
    setDrafts((current) => {
      const before = current[key];
      return {
        ...current,
        [key]:
          next.kind === "secret" && before.kind === "secret"
            ? { ...next, set: before.set }
            : next,
      };
    });
  }

  function refuse(next: SaveRefusal) {
    setRefusal(next);
    setEdited(new Set());
    if (
      next.kind === "fields" &&
      advanced.some((field) => field.key in next.problems)
    )
      setAdvancedOpen(true);
  }

  async function reload() {
    const { data, isError } = await instances.refetch();
    if (isError) {
      refuse(saveRefusal(t, null, entry));
      return;
    }
    const latest = data?.find(
      (row) =>
        row.connector === base.instance?.connector &&
        row.source_id === base.instance.source_id
    );
    if (!latest) {
      refuse({ kind: "message", text: t("connectors.manage.errors.removed") });
      return;
    }
    const latestDrafts = initialDrafts(entry, latest);
    const others = changedFields(opened.initial, latestDrafts);
    if (latest.display_name !== opened.instance?.display_name)
      others.add("display_name");
    setChanged(others);
    if (advanced.some((field) => others.has(field.key))) setAdvancedOpen(true);
    setDrafts((current) =>
      rebaseDrafts(entry, base.initial, current, latestDrafts)
    );
    setName((current) =>
      current === base.instance?.display_name ? latest.display_name : current
    );
    setBase({
      instance: latest,
      initial: latestDrafts,
      routeChanged:
        base.routeChanged ||
        asksSecretsAgain(entry, base.initial, latestDrafts),
    });
    refuse({ kind: "stale" });
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    const local = {
      ...(name.trim() === ""
        ? { display_name: t("connectors.manage.errors.required") }
        : {}),
      ...requiredProblems(t, entry, shown),
      ...limitProblems(t, entry, shown),
      ...secretsAgainProblems(t, entry, base.initial, drafts, again),
    };
    if (Object.keys(local).length > 0) {
      refuse({ kind: "fields", problems: local });
      return;
    }
    setRefusal(null);
    const displayName = name.trim();
    const write: InstanceWrite = base.instance
      ? {
          kind: "change",
          instance: base.instance,
          body: {
            ...(displayName === base.instance.display_name
              ? {}
              : { display_name: displayName }),
            fields: patchFields(entry, base.initial, drafts),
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
    save.mutate(write, {
      onSuccess: onSaved,
      onError: (error) => {
        if (write.kind === "change" && changedByOthers(error)) void reload();
        else refuse(saveRefusal(t, error, entry));
      },
    });
  }

  const fieldOf = (field: CatalogField) => (
    <ConnectorField
      key={field.key}
      field={field}
      draft={shown[field.key]}
      required={field.required || reentered(field)}
      note={
        reentered(field) && !problems[field.key]
          ? t("connectors.manage.enter_again")
          : undefined
      }
      changedByOther={changed.has(field.key)}
      problem={problems[field.key]}
      onChange={(next) => change(field.key, next)}
      onLeave={() => setLeft((current) => new Set(current).add(field.key))}
    />
  );

  return (
    <>
      <DialogHeader>
        <DialogTitle>
          {base.instance
            ? t("connectors.manage.edit_title", {
                connector: entry.title,
                name: base.instance.display_name,
              })
            : t("connectors.manage.add_title", { connector: entry.title })}
        </DialogTitle>
        {failure && <p className="text-sm text-destructive">{failure}</p>}
        {includes.count > 0 && (
          <DialogDescription>
            {t("connectors.manage.includes", includes)}
          </DialogDescription>
        )}
      </DialogHeader>
      {/* INVARIANT: the kit insets each direct child of DialogContent with its own padding, so the body sits in one wrapper. */}
      <div className="flex flex-col gap-4">
        {refusal?.kind === "stale" && (
          <Refusal text={t("connectors.manage.stale")} />
        )}
        <form
          ref={form}
          id={formId}
          noValidate
          onSubmit={submit}
          className="max-h-[calc(100dvh-14rem)] overflow-y-auto"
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
                aria-describedby={
                  [
                    changed.has("display_name") && `${formId}-name-changed`,
                    problems.display_name && `${formId}-name-error`,
                  ]
                    .filter(Boolean)
                    .join(" ") || undefined
                }
                value={name}
                onChange={(event) => {
                  setEdited((current) => new Set(current).add("display_name"));
                  setName(event.target.value);
                }}
              />
              {changed.has("display_name") && (
                <ChangedMark id={`${formId}-name-changed`} />
              )}
              {problems.display_name && (
                <FieldError id={`${formId}-name-error`}>
                  {problems.display_name}
                </FieldError>
              )}
            </Field>
            {required.map(fieldOf)}
            {advanced.length > 0 && (
              <Collapsible open={advancedOpen} onOpenChange={setAdvancedOpen}>
                <CollapsibleTrigger
                  className="w-auto text-sm font-medium"
                  render={
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      end={<ChevronDown aria-hidden />}
                    />
                  }
                >
                  {t("connectors.manage.advanced")}
                </CollapsibleTrigger>
                <CollapsibleContent>
                  <FieldGroup className="pt-4">
                    {advanced.map(fieldOf)}
                  </FieldGroup>
                </CollapsibleContent>
              </Collapsible>
            )}
          </FieldGroup>
        </form>
        {refusal?.kind === "message" && <Refusal text={refusal.text} />}
      </div>
      {/* INVARIANT: a press here leaves the focus in the field. A list item added on blur moves the buttons, and the click misses. */}
      <DialogFooter onMouseDown={(event) => event.preventDefault()}>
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

function Refusal({ text }: { text: string }) {
  return (
    <Alert variant="destructive">
      <TriangleAlert />
      <AlertDescription>{text}</AlertDescription>
    </Alert>
  );
}
