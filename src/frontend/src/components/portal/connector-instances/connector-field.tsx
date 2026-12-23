import { useId, useRef, type ClipboardEvent, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";

import {
  Button,
  Checkbox,
  Combobox,
  ComboboxChip,
  ComboboxChips,
  ComboboxChipsInput,
  DatePicker,
  Field,
  FieldContent,
  FieldDescription,
  FieldError,
  FieldLabel,
  Input,
} from "@gears-frontx/ui-kit";
import type { CatalogField } from "@/api/connector-instances-client";
import { pickedDay, pickerDate } from "@/lib/picker-day";
import {
  addTyped,
  type FieldDraft,
  type SecretAction,
} from "@/lib/portal/connector-form";

type Draft<K extends FieldDraft["kind"]> = Extract<FieldDraft, { kind: K }>;

interface Control {
  id: string;
  "aria-describedby": string | undefined;
  "aria-invalid": boolean | undefined;
  required: boolean;
}

export function ConnectorField({
  field,
  draft,
  required = field.required,
  note,
  problem,
  onChange,
}: {
  field: CatalogField;
  draft: FieldDraft;
  required?: boolean;
  note?: string;
  problem?: string;
  onChange: (draft: FieldDraft) => void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const label = field.title ?? field.key;
  const help = [
    note,
    field.description,
    draft.kind === "list" ? t("connectors.manage.list_hint") : undefined,
  ]
    .filter(Boolean)
    .join(" ");
  const helpId = help ? `${id}-help` : undefined;
  const errorId = problem ? `${id}-error` : undefined;
  const control: Control = {
    id,
    "aria-describedby":
      [helpId, errorId].filter(Boolean).join(" ") || undefined,
    "aria-invalid": problem ? true : undefined,
    required,
  };

  if (draft.kind === "checkbox")
    return (
      <Field orientation="horizontal" data-invalid={problem ? true : undefined}>
        <Checkbox
          {...control}
          checked={draft.value}
          onCheckedChange={(value) => onChange({ kind: "checkbox", value })}
        />
        <FieldContent>
          <FieldLabel htmlFor={id}>{label}</FieldLabel>
          <Help id={helpId} errorId={errorId} text={help} problem={problem} />
        </FieldContent>
      </Field>
    );

  return (
    <Field data-invalid={problem ? true : undefined}>
      <FieldLabel htmlFor={id}>
        {label}
        {required && <span aria-hidden="true">*</span>}
      </FieldLabel>
      {draft.kind === "list" ? (
        <ListInput
          {...control}
          field={field}
          draft={draft}
          onChange={onChange}
        />
      ) : draft.kind === "date" ? (
        <DateInput
          {...control}
          label={label}
          draft={draft}
          onChange={onChange}
        />
      ) : draft.kind === "secret" ? (
        <SecretInput
          {...control}
          {...nativeLimits(field)}
          clearable={!field.required}
          draft={draft}
          onChange={onChange}
        />
      ) : (
        <Input
          {...control}
          {...nativeLimits(field)}
          type={INPUT_TYPE[draft.kind]}
          inputMode={draft.kind === "number" ? "numeric" : undefined}
          value={draft.value}
          onChange={(event) =>
            onChange({ ...draft, value: event.target.value })
          }
        />
      )}
      <Help id={helpId} errorId={errorId} text={help} problem={problem} />
    </Field>
  );
}

const SAVED_DOTS = "•".repeat(12);
const INPUT_TYPE = { text: "text", number: "number" } as const;

type NativeLimits = ReturnType<typeof nativeLimits>;

function nativeLimits(field: CatalogField) {
  return {
    min: field.minimum ?? undefined,
    max: field.maximum ?? undefined,
    pattern: field.pattern ?? undefined,
  };
}

function Help({
  id,
  errorId,
  text,
  problem,
}: {
  id: string | undefined;
  errorId: string | undefined;
  text: string;
  problem: string | undefined;
}) {
  return (
    <>
      {text && <FieldDescription id={id}>{text}</FieldDescription>}
      {problem && <FieldError id={errorId}>{problem}</FieldError>}
    </>
  );
}

function DateInput({
  label,
  draft,
  onChange,
  ...control
}: Control & {
  label: string;
  draft: { value: string };
  onChange: (draft: FieldDraft) => void;
}) {
  const { t } = useTranslation();

  return (
    // WORKAROUND: the kit's DatePicker forwards no aria-describedby or aria-invalid, so the group around it carries them.
    <div
      role="group"
      aria-label={label}
      aria-describedby={control["aria-describedby"]}
      aria-invalid={control["aria-invalid"]}
    >
      <DatePicker
        variant="input"
        id={control.id}
        placeholder={t("connectors.manage.date_placeholder")}
        openCalendarLabel={t("connectors.manage.open_calendar", {
          field: label,
        })}
        selected={pickerDate(draft.value)}
        onSelect={(date) =>
          onChange({ kind: "date", value: date ? pickedDay(date) : "" })
        }
      />
    </div>
  );
}

function SecretInput({
  clearable,
  draft,
  onChange,
  ...control
}: Control &
  NativeLimits & {
    clearable: boolean;
    draft: Draft<"secret">;
    onChange: (draft: FieldDraft) => void;
  }) {
  const { t } = useTranslation();
  const input = useRef<HTMLInputElement>(null);
  const kept = draft.set && draft.action.kind === "keep";
  const saved = kept && !control["aria-invalid"];
  const savedId = `${control.id}-saved`;
  const choose = (action: SecretAction) => onChange({ ...draft, action });

  return (
    <div className="flex items-center gap-2">
      {/* SAFETY: the value is only what the admin types. The dots of a saved secret are a placeholder, so no secret reaches the page. */}
      <Input
        {...control}
        ref={input}
        type="password"
        autoComplete="new-password"
        className="focus:placeholder:text-transparent"
        placeholder={saved ? SAVED_DOTS : undefined}
        required={control.required && !saved}
        aria-describedby={
          [saved && savedId, control["aria-describedby"]]
            .filter(Boolean)
            .join(" ") || undefined
        }
        value={draft.action.kind === "replace" ? draft.action.value : ""}
        onChange={({ target: { value } }) =>
          choose(
            value === "" && draft.set
              ? { kind: "keep" }
              : { kind: "replace", value }
          )
        }
      />
      {saved && (
        <span id={savedId} className="sr-only">
          {t("connectors.manage.saved")}
        </span>
      )}
      {kept && clearable && (
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() => {
            choose({ kind: "clear" });
            input.current?.focus();
          }}
        >
          {t("connectors.manage.clear")}
        </Button>
      )}
    </div>
  );
}

function ListInput({
  field,
  draft,
  onChange,
  ...control
}: Control & {
  field: CatalogField;
  draft: Draft<"list">;
  onChange: (draft: FieldDraft) => void;
}) {
  const { t } = useTranslation();
  const add = (typed: string) => onChange(addTyped(field, { ...draft, typed }));

  // WORKAROUND: Base UI removes every item of the list on Escape, so its key handler does not run.
  function handleKey(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key !== "Enter" && event.key !== "Escape") return;
    (event as { preventBaseUIHandler?: () => void }).preventBaseUIHandler?.();
    if (event.key === "Escape") return;
    event.preventDefault();
    add(draft.typed);
  }

  // WORKAROUND: a one-line input drops the line breaks of a pasted list, so the paste is split first.
  function addPastedLines(event: ClipboardEvent<HTMLInputElement>) {
    const pasted = event.clipboardData.getData("text");
    if (!/[\r\n]/.test(pasted)) return;
    event.preventDefault();
    const { value, selectionStart, selectionEnd } = event.currentTarget;
    add(
      value.slice(0, selectionStart ?? 0) +
        pasted +
        value.slice(selectionEnd ?? value.length)
    );
  }

  return (
    <Combobox<string, true>
      multiple
      open={false}
      value={draft.value}
      inputValue={draft.typed}
      onValueChange={(value) => onChange({ ...draft, value })}
      onInputValueChange={(typed, { reason }) => {
        if (reason !== "input-change") return;
        if (typed.includes(",")) add(typed);
        else onChange({ ...draft, typed });
      }}
    >
      <ComboboxChips>
        {draft.value.map((item) => (
          <ComboboxChip
            key={item}
            removeLabel={t("connectors.manage.remove_item", { item })}
          >
            {item}
          </ComboboxChip>
        ))}
        <ComboboxChipsInput
          {...control}
          inputMode={field.items === "integer" ? "numeric" : undefined}
          onKeyDown={handleKey}
          onPaste={addPastedLines}
          onBlur={() => {
            if (draft.typed !== "") add(draft.typed);
          }}
        />
      </ComboboxChips>
    </Combobox>
  );
}
