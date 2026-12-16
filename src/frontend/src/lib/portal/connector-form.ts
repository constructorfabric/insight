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
    case "date": {
      const value = draft.value.trim();
      return value === "" ? undefined : value;
    }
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
    const draft = drafts[field.key];
    const value = draft && wireValue(field, draft);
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
    const before = initial[field.key];
    if (!draft || !before) continue;
    const value = wireValue(field, draft);
    if (draft.kind === "secret") {
      if (value !== undefined) fields[field.key] = value;
      continue;
    }
    if (JSON.stringify(value) !== JSON.stringify(wireValue(field, before)))
      fields[field.key] = value ?? null;
  }
  return fields;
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
