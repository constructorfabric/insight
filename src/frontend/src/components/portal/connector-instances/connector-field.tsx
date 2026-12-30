import { CalendarIcon } from "lucide-react";
import {
  useId,
  useRef,
  useState,
  type ClipboardEvent,
  type KeyboardEvent,
} from "react";
import { useTranslation } from "react-i18next";

import {
  Badge,
  Button,
  Calendar,
  Checkbox,
  Combobox,
  ComboboxChip,
  ComboboxChips,
  ComboboxChipsInput,
  Field,
  FieldContent,
  FieldDescription,
  FieldError,
  FieldLabel,
  Input,
  Popover,
  PopoverContent,
  PopoverTrigger,
  Textarea,
} from "@gears-frontx/ui-kit";
import type { CatalogField } from "@/api/connector-instances-client";
import { pickedDay } from "@/lib/picker-day";
import {
  addTyped,
  splitsAtComma,
  typedDay,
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
  changedByOther = false,
  problem,
  onChange,
  onLeave,
}: {
  field: CatalogField;
  draft: FieldDraft;
  required?: boolean;
  note?: string;
  changedByOther?: boolean;
  problem?: string;
  onChange: (draft: FieldDraft) => void;
  onLeave?: () => void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const label = field.title ?? field.key;
  const help = [
    note,
    field.description,
    draft.kind === "list" && t("connectors.manage.list_hint"),
    draft.kind === "lines" && t("connectors.manage.lines_hint"),
  ]
    .filter(Boolean)
    .join(" ");
  const helpId = help ? `${id}-help` : undefined;
  const errorId = problem ? `${id}-error` : undefined;
  const changedId = changedByOther ? `${id}-changed` : undefined;
  const control: Control = {
    id,
    "aria-describedby":
      [changedId, helpId, errorId].filter(Boolean).join(" ") || undefined,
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
          {changedId && <ChangedMark id={changedId} />}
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
          onLeave={onLeave}
        />
      ) : draft.kind === "secret" ? (
        <SecretInput
          {...control}
          {...nativeLimits(field)}
          clearable={!field.required}
          draft={draft}
          onChange={onChange}
        />
      ) : draft.kind === "lines" ||
        (draft.kind === "text" && field.multiline) ? (
        <Textarea
          {...control}
          rows={5}
          className="max-h-[40vh] overflow-y-auto"
          value={draft.value}
          onChange={(event) =>
            onChange({ ...draft, value: event.target.value })
          }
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
      {changedId && <ChangedMark id={changedId} />}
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

export function ChangedMark({ id }: { id: string }) {
  const { t } = useTranslation();
  return (
    <div>
      <Badge id={id} variant="warning">
        {t("connectors.manage.changed_by_other")}
      </Badge>
    </div>
  );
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
  onLeave,
  ...control
}: Control & {
  label: string;
  draft: { value: string };
  onChange: (draft: FieldDraft) => void;
  onLeave?: () => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const selected = typedDay(draft.value);

  return (
    <Input
      {...control}
      autoComplete="off"
      placeholder={t("connectors.manage.date_placeholder")}
      value={draft.value}
      onChange={(event) =>
        onChange({ kind: "date", value: event.target.value })
      }
      onKeyDown={(event) => {
        if (event.key === "ArrowDown") setOpen(true);
      }}
      onBlur={onLeave}
      end={
        <Popover open={open} onOpenChange={setOpen}>
          <PopoverTrigger
            render={
              <Button
                type="button"
                variant="ghost"
                size="sm"
                icon={<CalendarIcon />}
                aria-label={t("connectors.manage.open_calendar", {
                  field: label,
                })}
              />
            }
          />
          <PopoverContent align="end" className="w-auto p-0">
            <Calendar
              mode="single"
              required
              fixedWeeks
              defaultMonth={selected}
              selected={selected}
              onSelect={(date) => {
                onChange({ kind: "date", value: pickedDay(date) });
                setOpen(false);
              }}
            />
          </PopoverContent>
        </Popover>
      }
    />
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
        if (splitsAtComma(field) && typed.includes(",")) add(typed);
        else onChange({ ...draft, typed });
      }}
    >
      <ComboboxChips aria-invalid={control["aria-invalid"]}>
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
