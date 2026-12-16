import type { TFunction } from "i18next";

import type {
  CatalogEntry,
  CatalogField,
  ConnectorInstance,
  JsonValue,
} from "@/api/connector-instances-client";
import { ConnectorsApiError } from "@/api/connectors-client";

export type SecretAction =
  { kind: "keep" } | { kind: "replace"; value: string } | { kind: "clear" };

export type FieldDraft =
  | { kind: "text" | "date" | "number"; value: string }
  | { kind: "checkbox"; value: boolean }
  | { kind: "list"; value: string[] }
  | { kind: "secret"; set: boolean; action: SecretAction };

export type Drafts = Record<string, FieldDraft>;

export type SaveRefusal =
  | { kind: "fields"; problems: Record<string, string> }
  | { kind: "stale" }
  | { kind: "refused"; detail: string }
  | { kind: "failed" };

export function orderedFields(entry: CatalogEntry): CatalogField[] {
  const rank = (field: CatalogField) => field.order ?? Number.POSITIVE_INFINITY;
  return entry.fields.toSorted((a, b) => rank(a) - rank(b));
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
    case "array":
      return {
        kind: "list",
        value: Array.isArray(stored) ? stored.map(String) : [],
      };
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
      const draft = draftOf(field, instance.fields[field.key]);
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

function wireValue(
  field: CatalogField,
  draft: FieldDraft
): JsonValue | undefined {
  switch (draft.kind) {
    case "text":
    case "date":
      return draft.value === "" ? undefined : draft.value;
    case "number":
      return draft.value.trim() === "" ? undefined : Number(draft.value);
    case "checkbox":
      return draft.value;
    case "list":
      if (draft.value.length === 0) return undefined;
      return field.items === "integer" ? draft.value.map(Number) : draft.value;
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
  const fields: Record<string, JsonValue | null> = {};
  for (const field of entry.fields) {
    const draft = drafts[field.key];
    const value = wireValue(field, draft);
    if (draft.kind === "secret") {
      if (value !== undefined) fields[field.key] = value;
      continue;
    }
    if (
      JSON.stringify(value) !==
      JSON.stringify(wireValue(field, initial[field.key]))
    )
      fields[field.key] = value ?? null;
  }
  return fields;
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
    case "date":
      return textProblem(t, field, draft.value);
    case "secret":
      return draft.action.kind === "replace"
        ? textProblem(t, field, draft.action.value)
        : null;
    case "list":
      return draft.value.length === 0
        ? null
        : countProblem(t, field, draft.value.length);
    case "checkbox":
      return null;
  }
}

function rangeProblem(
  t: TFunction,
  { minimum, maximum }: CatalogField,
  value: number
): string | null {
  if (minimum !== undefined && value < minimum)
    return t("connectors.manage.limits.too_small", { minimum });
  if (maximum !== undefined && value > maximum)
    return t("connectors.manage.limits.too_large", { maximum });
  return null;
}

function textProblem(
  t: TFunction,
  { min_length, max_length, pattern }: CatalogField,
  text: string
): string | null {
  if (text.trim() === "") return null;
  const length = [...text].length;
  if (min_length !== undefined && length < min_length)
    return t("connectors.manage.limits.too_short", { count: min_length });
  if (max_length !== undefined && length > max_length)
    return t("connectors.manage.limits.too_long", { count: max_length });
  if (pattern && !matchesWhole(pattern, text))
    return t("connectors.manage.limits.pattern");
  return null;
}

function countProblem(
  t: TFunction,
  { min_items, max_items }: CatalogField,
  count: number
): string | null {
  if (min_items !== undefined && count < min_items)
    return t("connectors.manage.limits.too_few", { count: min_items });
  if (max_items !== undefined && count > max_items)
    return t("connectors.manage.limits.too_many", { count: max_items });
  return null;
}

function matchesWhole(pattern: string, text: string): boolean {
  try {
    return new RegExp(`^(?:${pattern})$`, "v").test(text);
  } catch {
    return true;
  }
}

interface Violation {
  field?: string;
  description?: string;
}

export function saveRefusal(
  error: unknown,
  keys: ReadonlySet<string>
): SaveRefusal {
  if (!(error instanceof ConnectorsApiError)) return { kind: "failed" };
  if (error.status === 412) return { kind: "stale" };
  if (error.status >= 500 || error.status < 400) return { kind: "failed" };

  const body = error.body as {
    detail?: string;
    context?: { field_violations?: Violation[] };
  } | null;
  const violations = body?.context?.field_violations ?? [];
  const problems: Record<string, string> = {};
  const unplaced: string[] = [];
  for (const { field, description } of violations) {
    if (!description) continue;
    if (field !== undefined && keys.has(field)) problems[field] = description;
    else unplaced.push(description);
  }
  if (unplaced.length === 0 && Object.keys(problems).length > 0)
    return { kind: "fields", problems };

  const detail = unplaced.join(" ") || body?.detail;
  return detail ? { kind: "refused", detail } : { kind: "failed" };
}

export function refusalText(t: TFunction, refusal: SaveRefusal): string | null {
  switch (refusal.kind) {
    case "fields":
      return null;
    case "stale":
      return t("connectors.manage.stale");
    case "refused":
      return refusal.detail;
    case "failed":
      return t("connectors.manage.failed");
  }
}
