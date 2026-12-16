import { describe, expect, it } from "vitest";

import type {
  CatalogEntry,
  CatalogField,
  ConnectorInstance,
} from "@/api/connector-instances-client";
import { ConnectorsApiError } from "@/api/connectors-client";
import i18n from "@/i18n";

import {
  createFields,
  initialDrafts,
  limitProblems,
  orderedFields,
  patchFields,
  saveRefusal,
  type Drafts,
  type FieldDraft,
} from "./connector-form";

const field = (
  key: string,
  rest: Partial<CatalogField> = {}
): CatalogField => ({
  key,
  type: "string",
  required: false,
  secret: false,
  ...rest,
});

const ENTRY: CatalogEntry = {
  name: "example",
  title: "Example",
  area: "git",
  schedule: [],
  ui_supported: true,
  bundled_connectors: [],
  fields: [
    field("token", { secret: true, required: true, order: 1 }),
    field("spare_token", { secret: true }),
    field("orgs", { type: "array", items: "string", order: 2 }),
    field("project_ids", { type: "array", items: "integer" }),
    field("start", { format: "date", default: "2020-01-01" }),
    field("page_size", { type: "integer", order: 0 }),
    field("use_ssl", { type: "boolean" }),
    field("note"),
  ],
};

const INSTANCE: ConnectorInstance = {
  connector: "example",
  source_id: "example-a",
  display_name: "A",
  managed_by: "connectors-api",
  read_only: false,
  revision: "7",
  fields: { orgs: ["example-org"], page_size: 50, note: "kept", use_ssl: true },
  secret_fields: { token: { set: true }, spare_token: { set: true } },
  bundled: [],
  state: "configured",
  reason: null,
  created_by: null,
  created_at: null,
  updated_by: null,
  updated_at: null,
};

describe("orderedFields", () => {
  it("puts fields in catalog order, unordered fields last in their listed order", () => {
    expect(orderedFields(ENTRY).map((f) => f.key)).toEqual([
      "page_size",
      "token",
      "orgs",
      "spare_token",
      "project_ids",
      "start",
      "use_ssl",
      "note",
    ]);
  });
});

describe("initialDrafts", () => {
  it("gives each catalog field the input that fits its type", () => {
    const drafts = initialDrafts(ENTRY);

    expect(drafts).toEqual({
      token: {
        kind: "secret",
        set: false,
        action: { kind: "replace", value: "" },
      },
      spare_token: {
        kind: "secret",
        set: false,
        action: { kind: "replace", value: "" },
      },
      orgs: { kind: "list", value: [] },
      project_ids: { kind: "list", value: [] },
      start: { kind: "date", value: "2020-01-01" },
      page_size: { kind: "number", value: "" },
      use_ssl: { kind: "checkbox", value: false },
      note: { kind: "text", value: "" },
    });
  });

  it("starts an edit from the stored values and keeps each set secret", () => {
    const drafts = initialDrafts(ENTRY, INSTANCE);

    expect(drafts.token).toEqual({
      kind: "secret",
      set: true,
      action: { kind: "keep" },
    });
    expect(drafts.orgs).toEqual({ kind: "list", value: ["example-org"] });
    expect(drafts.page_size).toEqual({ kind: "number", value: "50" });
    expect(drafts.use_ssl).toEqual({ kind: "checkbox", value: true });
  });
});

describe("createFields", () => {
  it("sends typed values and leaves out empty optional fields", () => {
    const drafts: Drafts = {
      ...initialDrafts(ENTRY),
      token: {
        kind: "secret",
        set: false,
        action: { kind: "replace", value: "t0k3n" },
      },
      orgs: { kind: "list", value: ["example-org"] },
      project_ids: { kind: "list", value: ["4", "12"] },
      page_size: { kind: "number", value: "100" },
      note: { kind: "text", value: " as typed " },
    };

    expect(createFields(ENTRY, drafts)).toEqual({
      token: "t0k3n",
      orgs: ["example-org"],
      project_ids: [4, 12],
      start: "2020-01-01",
      page_size: 100,
      use_ssl: false,
      note: " as typed ",
    });
  });
});

describe("limitProblems", () => {
  const LIMITED: CatalogEntry = {
    ...ENTRY,
    fields: [
      field("size", { type: "integer", minimum: 1, maximum: 300 }),
      field("domain", {
        min_length: 3,
        max_length: 5,
        pattern: "[a-z\\-]+",
      }),
      field("key", { secret: true, max_length: 4 }),
      field("orgs", { type: "array", min_items: 2, max_items: 3 }),
    ],
  };
  const check = (key: string, draft: FieldDraft) =>
    limitProblems(i18n.t, LIMITED, {
      ...initialDrafts(LIMITED),
      [key]: draft,
    })[key];
  const text = (value: string): FieldDraft => ({ kind: "text", value });
  const list = (...value: string[]): FieldDraft => ({ kind: "list", value });
  const secret = (value: string): FieldDraft => ({
    kind: "secret",
    set: true,
    action: { kind: "replace", value },
  });

  it.each([
    ["size", { kind: "number", value: "0" }, "Enter a number of 1 or more."],
    [
      "size",
      { kind: "number", value: "301" },
      "Enter a number of 300 or less.",
    ],
    ["domain", text("ab"), "Enter 3 characters or more."],
    ["domain", text("abcdef"), "Enter 5 characters or fewer."],
    [
      "domain",
      text("ab_c"),
      "Enter a value in the form that the connector accepts.",
    ],
    [
      "domain",
      text("abc\nd"),
      "Enter a value in the form that the connector accepts.",
    ],
    ["key", secret("12345"), "Enter 4 characters or fewer."],
    ["orgs", list("a"), "Enter 2 items or more."],
    ["orgs", list("a", "b", "c", "d"), "Enter 3 items or fewer."],
  ] satisfies [string, FieldDraft, string][])(
    "refuses %s = %j past its limit",
    (key, draft, problem) => {
      expect(check(key, draft)).toBe(problem);
    }
  );

  it.each([
    ["size", { kind: "number", value: "1" }],
    ["size", { kind: "number", value: "300" }],
    ["size", { kind: "number", value: "" }],
    ["domain", text("a-b")],
    ["domain", text("  ")],
    ["key", secret("1234")],
    ["key", secret("\u{1F600}\u{1F600}\u{1F600}\u{1F600}")],
    ["key", { kind: "secret", set: true, action: { kind: "keep" } }],
    ["orgs", list("a", "b", "c")],
    ["orgs", list()],
  ] satisfies [string, FieldDraft][])(
    "accepts %s = %j inside its limits or left empty",
    (key, draft) => {
      expect(check(key, draft)).toBeUndefined();
    }
  );
});

describe("patchFields", () => {
  const initial = initialDrafts(ENTRY, INSTANCE);

  it("sends nothing when nothing changed", () => {
    expect(patchFields(ENTRY, initial, initial)).toEqual({});
  });

  it("sends changed plain fields, and null for a field the admin emptied", () => {
    const drafts: Drafts = {
      ...initial,
      orgs: { kind: "list", value: ["example-org", "example-lab"] },
      note: { kind: "text", value: "" },
    };

    expect(patchFields(ENTRY, initial, drafts)).toEqual({
      orgs: ["example-org", "example-lab"],
      note: null,
    });
  });

  it("keeps, replaces or clears a secret as the admin chose", () => {
    const drafts: Drafts = {
      ...initial,
      token: {
        kind: "secret",
        set: true,
        action: { kind: "replace", value: "new" },
      },
      spare_token: { kind: "secret", set: true, action: { kind: "clear" } },
    };

    expect(patchFields(ENTRY, initial, drafts)).toEqual({
      token: "new",
      spare_token: null,
    });
  });

  it("keeps a secret whose replacement is still empty", () => {
    const drafts: Drafts = {
      ...initial,
      token: {
        kind: "secret",
        set: true,
        action: { kind: "replace", value: "" },
      },
    };

    expect(patchFields(ENTRY, initial, drafts)).toEqual({});
  });
});

describe("saveRefusal", () => {
  const keys = new Set(["display_name", "token"]);
  const problem = (status: number, context: unknown, detail = "Refused.") =>
    new ConnectorsApiError(status, { status, detail, context });

  it("marks each field the service refused", () => {
    const error = problem(400, {
      field_violations: [
        { field: "token", description: "Enter a value." },
        { field: "display_name", description: "Enter a name." },
      ],
    });

    expect(saveRefusal(error, keys)).toEqual({
      kind: "fields",
      problems: { token: "Enter a value.", display_name: "Enter a name." },
    });
  });

  it("shows the service reason when a refusal names no field of the form", () => {
    const error = problem(400, {
      field_violations: [{ field: "Content-Type", description: "Wrong type." }],
    });

    expect(saveRefusal(error, keys)).toEqual({
      kind: "refused",
      detail: "Wrong type.",
    });
  });

  it("tells a conflict by the service reason", () => {
    expect(
      saveRefusal(problem(409, {}, "The name Example is in use."), keys)
    ).toEqual({
      kind: "refused",
      detail: "The name Example is in use.",
    });
  });

  it("tells a stale revision apart", () => {
    expect(saveRefusal(problem(412, {}), keys)).toEqual({ kind: "stale" });
  });

  it("treats a server or network failure as a failure to retry", () => {
    expect(saveRefusal(problem(503, {}), keys)).toEqual({ kind: "failed" });
    expect(saveRefusal(new TypeError("offline"), keys)).toEqual({
      kind: "failed",
    });
  });
});
