import type { TFunction } from "i18next";

import type {
  CatalogEntry,
  CatalogField,
  ConnectorInstance,
  JsonValue,
} from "@/api/connector-instances-client";
import { ConnectorsApiError } from "@/api/connectors-client";
import { pickedDay, pickerDate } from "@/lib/picker-day";

export type SecretAction =
  { kind: "keep" } | { kind: "replace"; value: string } | { kind: "clear" };

export type FieldDraft =
  | { kind: "text" | "lines" | "date" | "number"; value: string }
  | { kind: "checkbox"; value: boolean }
  | { kind: "list"; value: string[]; typed: string }
  | { kind: "secret"; set: boolean; action: SecretAction };

export type Drafts = Record<string, FieldDraft>;

export type SaveRefusal =
  | { kind: "fields"; problems: Record<string, string> }
  | { kind: "stale" }
  | { kind: "message"; text: string };

export function orderedFields(entry: CatalogEntry): CatalogField[] {
  const rank = (field: CatalogField) => field.order ?? Number.POSITIVE_INFINITY;
  return entry.fields.toSorted((a, b) => rank(a) - rank(b));
}

export function fieldSections(entry: CatalogEntry): {
  required: CatalogField[];
  advanced: CatalogField[];
} {
  const fields = orderedFields(entry);
  return {
    required: fields.filter((field) => field.required),
    advanced: fields.filter((field) => !field.required),
  };
}

function draftOf(
  field: CatalogField,
  stored: JsonValue | undefined
): FieldDraft {
  const text = stored === undefined || stored === null ? "" : String(stored);
  if (field.secret)
    return {
      kind: "secret",
      set: false,
      action: { kind: "replace", value: "" },
    };
  switch (field.type) {
    case "array": {
      const items = Array.isArray(stored) ? stored.map(String) : [];
      return field.multiline
        ? { kind: "lines", value: items.join("\n") }
        : { kind: "list", value: items, typed: "" };
    }
    case "boolean":
      return { kind: "checkbox", value: stored === true };
    case "integer":
      return { kind: "number", value: text };
    case "string":
      return { kind: field.format === "date" ? "date" : "text", value: text };
  }
}

export function initialDrafts(
  entry: CatalogEntry,
  instance?: ConnectorInstance
): Drafts {
  return Object.fromEntries(
    entry.fields.map((field) => {
      if (instance === undefined)
        return [field.key, draftOf(field, field.default)];
      const stored = instance.fields[field.key];
      // INVARIANT: the service refuses a change while a required value is missing, so the form shows that one empty.
      const draft = draftOf(
        field,
        field.required ? stored : (stored ?? field.default)
      );
      const set = instance.secret_fields[field.key]?.set === true;
      return [
        field.key,
        draft.kind === "secret" && set
          ? { kind: "secret", set, action: { kind: "keep" } }
          : draft,
      ];
    })
  );
}

type ListDraft = Extract<FieldDraft, { kind: "list" }>;

const fitsItems = (items: CatalogField["items"], item: string) =>
  items !== "integer" || /^-?\d+$/.test(item);

export const splitsAtComma = ({ format }: Pick<CatalogField, "format">) =>
  format !== "regex";

export function addTyped(
  field: Pick<CatalogField, "items" | "format">,
  { value, typed }: ListDraft
): ListDraft {
  const fits = (item: string) => fitsItems(field.items, item);
  const parts = typed
    .split(splitsAtComma(field) ? /[,\r\n]+/ : /[\r\n]+/)
    .map((part) => part.trim())
    .filter((part) => part !== "");

  return {
    kind: "list",
    value: [...new Set([...value, ...parts.filter(fits)])],
    typed: parts.filter((part) => !fits(part)).join(", "),
  };
}

function itemsOfLines(text: string): string[] {
  const lines = text.split(/\r?\n/).map((line) => line.trim());
  return lines.slice(0, lines.findLastIndex((line) => line !== "") + 1);
}

export function typedDay(text: string): Date | undefined {
  const day = text.trim();
  const date = pickerDate(day);
  return date && pickedDay(date) === day ? date : undefined;
}

function wireValue(
  field: CatalogField,
  draft: FieldDraft
): JsonValue | undefined {
  switch (draft.kind) {
    case "text":
      return draft.value === "" ? undefined : draft.value;
    case "date":
      return draft.value.trim() || undefined;
    case "number":
      return draft.value.trim() === "" ? undefined : Number(draft.value);
    case "checkbox":
      return draft.value;
    case "list":
      return listValue(field, addTyped(field, draft).value);
    case "lines":
      return listValue(field, itemsOfLines(draft.value));
    case "secret":
      switch (draft.action.kind) {
        case "keep":
          return undefined;
        case "clear":
          return null;
        case "replace":
          return draft.action.value === "" ? undefined : draft.action.value;
      }
  }
}

function listValue(
  { items }: CatalogField,
  value: string[]
): JsonValue | undefined {
  if (value.length === 0) return undefined;
  return items === "integer" ? value.map(Number) : value;
}

const sameValue = (left: JsonValue | undefined, right: JsonValue | undefined) =>
  JSON.stringify(left) === JSON.stringify(right);

export function holdsValue(field: CatalogField, draft: FieldDraft): boolean {
  if (draft.kind === "secret")
    return draft.set || wireValue(field, draft) !== undefined;
  const value = wireValue(field, draft);
  return (
    value !== undefined &&
    !sameValue(value, wireValue(field, draftOf(field, field.default)))
  );
}

// SAFETY: a secret must not go to an address or account that changed after it was entered, so each one is entered again.
export function asksSecretsAgain(
  entry: CatalogEntry,
  initial: Drafts,
  drafts: Drafts
): boolean {
  return entry.fields.some(
    (field) =>
      (field.network != null || field.credential_route) &&
      !sameValue(
        wireValue(field, drafts[field.key]),
        wireValue(field, initial[field.key])
      )
  );
}

export function shownDrafts(drafts: Drafts, again: boolean): Drafts {
  if (!again) return drafts;
  return Object.fromEntries(
    Object.entries(drafts).map(([key, draft]) => [
      key,
      draft.kind === "secret"
        ? {
            kind: "secret",
            set: false,
            action:
              draft.action.kind === "replace"
                ? draft.action
                : { kind: "replace", value: "" },
          }
        : draft,
    ])
  );
}

export function changedFields(opened: Drafts, latest: Drafts): Set<string> {
  return new Set(
    Object.keys(latest).filter(
      (key) => JSON.stringify(opened[key]) !== JSON.stringify(latest[key])
    )
  );
}

export function holdsUnsavedInput(opened: Drafts, drafts: Drafts): boolean {
  return [...changedFields(opened, drafts)].some((key) => {
    const draft = drafts[key];
    return !(
      draft.kind === "secret" &&
      draft.action.kind === "replace" &&
      draft.action.value === ""
    );
  });
}

export function createFields(
  entry: CatalogEntry,
  drafts: Drafts
): Record<string, JsonValue> {
  const fields: Record<string, JsonValue> = {};
  for (const field of entry.fields) {
    const value = wireValue(field, drafts[field.key]);
    if (value !== undefined && value !== null) fields[field.key] = value;
  }
  return fields;
}

export function patchFields(
  entry: CatalogEntry,
  initial: Drafts,
  drafts: Drafts
): Record<string, JsonValue | null> {
  const again = asksSecretsAgain(entry, initial, drafts);
  const fields: Record<string, JsonValue | null> = {};
  for (const field of entry.fields) {
    const draft = drafts[field.key];
    const value = wireValue(field, draft);
    if (draft.kind === "secret") {
      const before = initial[field.key];
      const unset = before.kind === "secret" && !before.set;
      if (value !== undefined) fields[field.key] = value;
      else if (again && unset) fields[field.key] = null;
      continue;
    }
    if (!sameValue(value, wireValue(field, initial[field.key])))
      fields[field.key] = value ?? null;
  }
  return fields;
}

export function secretsAgainProblems(
  t: TFunction,
  entry: CatalogEntry,
  initial: Drafts,
  drafts: Drafts,
  again: boolean
): Record<string, string> {
  if (!again) return {};
  const problems: Record<string, string> = {};
  for (const field of entry.fields) {
    const before = initial[field.key];
    const saved = before.kind === "secret" && before.set;
    if (saved && wireValue(field, drafts[field.key]) === undefined)
      problems[field.key] = t("connectors.manage.enter_again");
  }
  return problems;
}

export function requiredProblems(
  t: TFunction,
  entry: CatalogEntry,
  drafts: Drafts
): Record<string, string> {
  const problems: Record<string, string> = {};
  for (const field of entry.fields.filter(({ required }) => required)) {
    const draft = drafts[field.key];
    const empty =
      draft.kind === "secret"
        ? !holdsValue(field, draft)
        : wireValue(field, draft) === undefined;
    if (empty) problems[field.key] = t("connectors.manage.errors.required");
  }
  return problems;
}

export function limitProblems(
  t: TFunction,
  entry: CatalogEntry,
  drafts: Drafts
): Record<string, string> {
  const problems: Record<string, string> = {};
  for (const field of entry.fields) {
    const problem = limitProblem(t, field, drafts[field.key]);
    if (problem !== null) problems[field.key] = problem;
  }
  return problems;
}

function limitProblem(
  t: TFunction,
  field: CatalogField,
  draft: FieldDraft
): string | null {
  switch (draft.kind) {
    case "number":
      return draft.value === ""
        ? null
        : rangeProblem(t, field, Number(draft.value));
    case "text":
      return textProblem(t, field, draft.value);
    case "date":
      return draft.value.trim() === "" || typedDay(draft.value)
        ? null
        : t("connectors.manage.limits.not_date");
    case "secret":
      return draft.action.kind === "replace"
        ? textProblem(t, field, draft.action.value)
        : null;
    case "list": {
      const { value, typed } = addTyped(field, draft);
      if (typed !== "") return t("connectors.manage.limits.not_whole");
      return value.length === 0 ? null : countProblem(t, field, value.length);
    }
    case "lines": {
      const lines = itemsOfLines(draft.value);
      if (!lines.every((line) => fitsItems(field.items, line)))
        return t("connectors.manage.limits.not_whole");
      return lines.length === 0 ? null : countProblem(t, field, lines.length);
    }
    case "checkbox":
      return null;
  }
}

function rangeProblem(
  t: TFunction,
  { minimum, maximum }: CatalogField,
  value: number
): string | null {
  if (minimum != null && value < minimum)
    return t("connectors.manage.limits.too_small", { minimum });
  if (maximum != null && value > maximum)
    return t("connectors.manage.limits.too_large", { maximum });
  return null;
}

function textProblem(
  t: TFunction,
  { min_length, max_length }: CatalogField,
  text: string
): string | null {
  if (text.trim() === "") return null;
  const length = [...text].length;
  if (min_length != null && length < min_length)
    return t("connectors.manage.limits.too_short", { count: min_length });
  if (max_length != null && length > max_length)
    return t("connectors.manage.limits.too_long", { count: max_length });
  return null;
}

function countProblem(
  t: TFunction,
  { min_items, max_items }: CatalogField,
  count: number
): string | null {
  if (min_items != null && count < min_items)
    return t("connectors.manage.limits.too_few", { count: min_items });
  if (max_items != null && count > max_items)
    return t("connectors.manage.limits.too_many", { count: max_items });
  return null;
}

export function rebaseDrafts(
  entry: CatalogEntry,
  opened: Drafts,
  typed: Drafts,
  latest: Drafts
): Drafts {
  const again = asksSecretsAgain(entry, opened, latest);
  return Object.fromEntries(
    Object.entries(latest).map(([key, draft]) => {
      if (again && draft.kind === "secret")
        return [key, { ...draft, action: { kind: "replace", value: "" } }];
      const untouched =
        JSON.stringify(typed[key]) === JSON.stringify(opened[key]);
      return [key, untouched ? draft : typed[key]];
    })
  );
}

interface Refusal {
  detail?: unknown;
  context?: {
    field_violations?: { field?: unknown; description?: unknown }[];
    violations?: { type?: string }[];
  };
}

const CONFLICT_TEXT: Record<string, string> = {
  INSTANCE_LIMIT: "connectors.manage.errors.limit",
  READ_ONLY: "connectors.manage.errors.read_only",
};

const FAILED_TEXT = {
  save: "connectors.manage.errors.failed",
  remove: "connectors.manage.errors.remove_failed",
} as const;

export const changedByOthers = (error: unknown) =>
  error instanceof ConnectorsApiError &&
  (error.status === 404 || error.status === 412);

export function saveRefusal(
  t: TFunction,
  error: unknown,
  entry: CatalogEntry | null,
  action: keyof typeof FAILED_TEXT = "save"
): SaveRefusal {
  const failed: SaveRefusal = {
    kind: "message",
    text: t(FAILED_TEXT[action]),
  };
  if (!(error instanceof ConnectorsApiError)) return failed;
  const body = error.body as Refusal | null;

  switch (error.status) {
    case 412:
      return { kind: "stale" };
    case 428:
      return { kind: "message", text: t("connectors.manage.errors.reload") };
    case 503:
      return {
        kind: "message",
        text: t("connectors.manage.errors.unavailable"),
      };
    case 409: {
      const code = body?.context?.violations?.[0]?.type ?? "";
      if (entry && code === "DISPLAY_NAME_IN_USE")
        return {
          kind: "fields",
          problems: {
            display_name: t("connectors.manage.errors.name_in_use", {
              connector: entry.title,
            }),
          },
        };
      const text = CONFLICT_TEXT[code];
      return text ? { kind: "message", text: t(text) } : failed;
    }
    case 400:
      return fieldRefusal(body, entry) ?? failed;
    default:
      return failed;
  }
}

function fieldRefusal(
  body: Refusal | null,
  entry: CatalogEntry | null
): SaveRefusal | null {
  const keys = new Set(
    entry ? ["display_name", ...entry.fields.map(({ key }) => key)] : []
  );
  const problems: Record<string, string> = {};
  const unplaced: string[] = [];
  for (const { field, description } of body?.context?.field_violations ?? []) {
    if (typeof description !== "string" || description === "") continue;
    if (typeof field === "string" && keys.has(field))
      problems[field] = description;
    else unplaced.push(description);
  }
  if (unplaced.length === 0 && Object.keys(problems).length > 0)
    return { kind: "fields", problems };

  const detail = typeof body?.detail === "string" ? body.detail : "";
  const text = unplaced.join(" ") || detail;
  return text ? { kind: "message", text } : null;
}
