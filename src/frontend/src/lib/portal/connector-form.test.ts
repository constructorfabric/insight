import { describe, expect, it } from "vitest";

import type {
  CatalogEntry,
  CatalogField,
  ConnectorInstance,
} from "@/api/connector-instances-client";
import { ConnectorsApiError } from "@/api/connectors-client";
import i18n from "@/i18n";

import {
  addTyped,
  asksSecretsAgain,
  createFields,
  fieldSections,
  holdsUnsavedInput,
  holdsValue,
  initialDrafts,
  limitProblems,
  orderedFields,
  patchFields,
  rebaseDrafts,
  requiredProblems,
  saveRefusal,
  secretsAgainProblems,
  shownDrafts,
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
  credential_route: false,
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
  status: { state: "working" },
  actions: ["sync_now", "pause"],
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
      orgs: { kind: "list", value: [], typed: "" },
      project_ids: { kind: "list", value: [], typed: "" },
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
    expect(drafts.orgs).toEqual({
      kind: "list",
      value: ["example-org"],
      typed: "",
    });
    expect(drafts.page_size).toEqual({ kind: "number", value: "50" });
    expect(drafts.use_ssl).toEqual({ kind: "checkbox", value: true });
  });

  it("shows the default of an optional field that is not stored, and a missing required field empty", () => {
    const entry: CatalogEntry = {
      ...ENTRY,
      fields: [
        field("use_ssl", { type: "boolean", default: true }),
        field("page_size", { type: "integer", default: 100 }),
        field("start", { format: "date", default: "2020-01-01" }),
        field("since", {
          format: "date",
          default: "2020-01-01",
          required: true,
        }),
      ],
    };
    const stored = (fields: ConnectorInstance["fields"]) =>
      initialDrafts(entry, { ...INSTANCE, fields });

    expect(stored({})).toEqual({
      use_ssl: { kind: "checkbox", value: true },
      page_size: { kind: "number", value: "100" },
      start: { kind: "date", value: "2020-01-01" },
      since: { kind: "date", value: "" },
    });
    expect(stored({ use_ssl: false }).use_ssl).toEqual({
      kind: "checkbox",
      value: false,
    });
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
      orgs: { kind: "list", value: ["example-org"], typed: "" },
      project_ids: { kind: "list", value: ["4", "12"], typed: "" },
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
      }),
      field("key", { secret: true, max_length: 4 }),
      field("orgs", { type: "array", min_items: 2, max_items: 3 }),
      field("ids", { type: "array", items: "integer" }),
      field("start", { format: "date" }),
    ],
  };
  const check = (key: string, draft: FieldDraft) =>
    limitProblems(i18n.t, LIMITED, {
      ...initialDrafts(LIMITED),
      [key]: draft,
    })[key];
  const text = (value: string): FieldDraft => ({ kind: "text", value });
  const list = (...value: string[]): FieldDraft => ({
    kind: "list",
    value,
    typed: "",
  });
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
    [
      "start",
      { kind: "date", value: "2026-02-31" },
      "Use the format YYYY-MM-DD.",
    ],
    [
      "start",
      { kind: "date", value: "January 01, 2026" },
      "Use the format YYYY-MM-DD.",
    ],
    ["domain", text("ab"), "Enter 3 characters or more."],
    ["domain", text("abcdef"), "Enter 5 characters or fewer."],
    ["key", secret("12345"), "Enter 4 characters or fewer."],
    ["orgs", list("a"), "Enter 2 items or more."],
    ["orgs", list("a", "b", "c", "d"), "Enter 3 items or fewer."],
  ] satisfies [string, FieldDraft, string][])(
    "refuses %s = %j past its limit",
    (key, draft, problem) => {
      expect(check(key, draft)).toBe(problem);
    }
  );

  it("counts the text left in a list box, and refuses a word in a list of numbers", () => {
    const left = (typed: string): FieldDraft => ({
      kind: "list",
      value: ["1"],
      typed,
    });

    expect(check("orgs", left("b"))).toBeUndefined();
    expect(check("orgs", left("1"))).toBe("Enter 2 items or more.");
    expect(check("ids", left("4, abc"))).toBe("Enter whole numbers only.");
  });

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
    ["start", { kind: "date", value: "" }],
    ["start", { kind: "date", value: " 2026-01-01 " }],
  ] satisfies [string, FieldDraft][])(
    "accepts %s = %j inside its limits or left empty",
    (key, draft) => {
      expect(check(key, draft)).toBeUndefined();
    }
  );
});

describe("holdsUnsavedInput", () => {
  const opened = initialDrafts(ENTRY, INSTANCE);

  it.each([
    ["nothing", {}, false],
    [
      "a Replace with no secret typed",
      {
        token: {
          kind: "secret",
          set: true,
          action: { kind: "replace", value: "" },
        },
      },
      false,
    ],
    [
      "a new secret",
      {
        token: {
          kind: "secret",
          set: true,
          action: { kind: "replace", value: "x" },
        },
      },
      true,
    ],
    [
      "a cleared secret",
      { spare_token: { kind: "secret", set: true, action: { kind: "clear" } } },
      true,
    ],
    [
      "text left in a list box",
      { orgs: { kind: "list", value: ["example-org"], typed: "ex" } },
      true,
    ],
  ] satisfies [string, Drafts, boolean][])(
    "is right for %s",
    (_what, changes, unsaved) => {
      expect(holdsUnsavedInput(opened, { ...opened, ...changes })).toBe(
        unsaved
      );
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
      orgs: { kind: "list", value: ["example-org", "example-lab"], typed: "" },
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

describe("values of many lines", () => {
  const entry: CatalogEntry = {
    ...ENTRY,
    fields: [
      field("query", { multiline: true }),
      field("rules", {
        type: "array",
        items: "string",
        format: "regex",
        multiline: true,
        max_items: 3,
      }),
      field("ids", { type: "array", items: "integer", multiline: true }),
      field("key", { secret: true, multiline: true }),
    ],
  };
  const stored = {
    query: "first\nsecond, third\n",
    rules: ["^a{1,3}$", "^b"],
    ids: [4, 12],
  };
  const initial = initialDrafts(entry, { ...INSTANCE, fields: stored });

  it("opens a list as one item per line, a text as it is, and a secret as a secret", () => {
    expect(initial).toEqual({
      query: { kind: "text", value: "first\nsecond, third\n" },
      rules: { kind: "lines", value: "^a{1,3}$\n^b" },
      ids: { kind: "lines", value: "4\n12" },
      key: {
        kind: "secret",
        set: false,
        action: { kind: "replace", value: "" },
      },
    });
  });

  it("sends nothing for untouched fields", () => {
    expect(patchFields(entry, initial, initial)).toEqual({});
  });

  it.each([
    ["query", "text", "first\n\n third, x\n", "first\n\n third, x\n"],
    ["rules", "lines", "^a{1,3}$\n  ^c,d ", ["^a{1,3}$", "^c,d"]],
    ["rules", "lines", "^a\r\n^b", ["^a", "^b"]],
    ["rules", "lines", "^a\n \n^b", ["^a", "", "^b"]],
    ["rules", "lines", "^a\n^b\n\n  \n", ["^a", "^b"]],
    ["rules", "lines", "\n \n", null],
    ["ids", "lines", "4\n15\n", [4, 15]],
  ] as const)("sends %s, a %s of %j, as %j", (key, kind, value, sent) => {
    const drafts: Drafts = { ...initial, [key]: { kind, value } };
    expect(patchFields(entry, initial, drafts)).toEqual({ [key]: sent });
  });

  it.each([
    ["rules", "a\nb\nc\nd", "Enter 3 items or fewer."],
    ["rules", "a\nb\nc\n\n", undefined],
    ["ids", "4\nabc", "Enter whole numbers only."],
    ["ids", "4\n\n5", "Enter whole numbers only."],
    ["ids", "-5\n4", undefined],
    ["ids", "-", "Enter whole numbers only."],
    ["ids", "+5", "Enter whole numbers only."],
    ["ids", "1.5", "Enter whole numbers only."],
    ["ids", "1e3", "Enter whole numbers only."],
    ["ids", "- 5", "Enter whole numbers only."],
    ["ids", "", undefined],
  ])("checks the limits of %s = %j", (key, value, problem) => {
    const drafts: Drafts = { ...initial, [key]: { kind: "lines", value } };
    expect(limitProblems(i18n.t, entry, drafts)[key]).toBe(problem);
  });
});

describe("a saved negative number", () => {
  it.each([
    ["a list of many lines", { type: "array", multiline: true }, [-5, 4]],
    ["a list of chips", { type: "array" }, [-5, 4]],
    ["a number", { type: "integer" }, -5],
  ] satisfies [string, Partial<CatalogField>, number | number[]][])(
    "does not block a save in %s",
    (_case, of, stored) => {
      const entry: CatalogEntry = {
        ...ENTRY,
        fields: [field("ids", { ...of, items: "integer" })],
      };
      const drafts = initialDrafts(entry, {
        ...INSTANCE,
        fields: { ids: stored },
      });

      expect(limitProblems(i18n.t, entry, drafts)).toEqual({});
      expect(patchFields(entry, drafts, drafts)).toEqual({});
      expect(createFields(entry, drafts)).toEqual({ ids: stored });
    }
  );
});

describe("addTyped", () => {
  it.each([
    ["-5", ["-5"], ""],
    ["-", [], "-"],
    ["+5", [], "+5"],
    ["1.5", [], "1.5"],
    ["1e3", [], "1e3"],
    ["- 5", [], "- 5"],
  ])("takes only whole numbers of %j into a list", (typed, value, left) => {
    expect(
      addTyped({ items: "integer" }, { kind: "list", value: [], typed })
    ).toEqual({ kind: "list", value, typed: left });
  });

  it.each([
    ["a plain list", undefined, "one, two\nthree", ["one", "two", "three"]],
    ["a regex list", "regex", "a{1,3}\nb,c", ["a{1,3}", "b,c"]],
  ])("splits what is typed in %s", (_case, format, typed, value) => {
    expect(
      addTyped({ items: "string", format }, { kind: "list", value: [], typed })
    ).toEqual({ kind: "list", value, typed: "" });
  });
});

describe("fieldSections", () => {
  it("puts required fields first and every optional field under advanced, each in catalog order", () => {
    const { required, advanced } = fieldSections(ENTRY);

    expect(required.map((f) => f.key)).toEqual(["token"]);
    expect(advanced.map((f) => f.key)).toEqual([
      "page_size",
      "orgs",
      "spare_token",
      "project_ids",
      "start",
      "use_ssl",
      "note",
    ]);
  });
});

describe("holdsValue", () => {
  const byKey = (key: string) => {
    const found = ENTRY.fields.find((f) => f.key === key);
    if (!found) throw new Error(key);
    return found;
  };

  it.each([
    ["start", { kind: "date", value: "2020-01-01" }, false],
    ["start", { kind: "date", value: "" }, false],
    ["start", { kind: "date", value: "2024-01-01" }, true],
    ["use_ssl", { kind: "checkbox", value: false }, false],
    ["use_ssl", { kind: "checkbox", value: true }, true],
    ["note", { kind: "text", value: "" }, false],
    ["orgs", { kind: "list", value: ["example-org"], typed: "" }, true],
    [
      "spare_token",
      { kind: "secret", set: false, action: { kind: "replace", value: "" } },
      false,
    ],
    [
      "spare_token",
      { kind: "secret", set: false, action: { kind: "replace", value: "x" } },
      true,
    ],
    [
      "spare_token",
      { kind: "secret", set: true, action: { kind: "keep" } },
      true,
    ],
  ] satisfies [string, FieldDraft, boolean][])(
    "says %s = %j holds a value: %s",
    (key, draft, holds) => {
      expect(holdsValue(byKey(key), draft)).toBe(holds);
    }
  );
});

describe("a changed address or account asks for each saved secret again", () => {
  const ROUTED: CatalogEntry = {
    ...ENTRY,
    fields: [
      field("url", { network: "url", required: true }),
      field("account", { credential_route: true }),
      field("note"),
      field("token", { secret: true, required: true }),
      field("spare_token", { secret: true }),
    ],
  };
  const STORED: ConnectorInstance = {
    ...INSTANCE,
    fields: { url: "https://a.example.com", account: "a", note: "n" },
    secret_fields: { token: { set: true }, spare_token: { set: false } },
  };
  const initial = initialDrafts(ROUTED, STORED);
  const text = (value: string): FieldDraft => ({ kind: "text", value });

  it.each([
    { change: "url", value: "https://b.example.com", again: true },
    { change: "account", value: "b", again: true },
    { change: "note", value: "other", again: false },
    { change: "url", value: "https://a.example.com", again: false },
  ])(
    "changing $change to $value asks again: $again",
    ({ change, value, again }) => {
      const drafts = { ...initial, [change]: text(value) };
      const asked = asksSecretsAgain(ROUTED, initial, drafts);

      expect(shownDrafts(drafts, asked).token).toEqual(
        again
          ? {
              kind: "secret",
              set: false,
              action: { kind: "replace", value: "" },
            }
          : initial.token
      );
      expect(
        Object.keys(
          secretsAgainProblems(i18n.t, ROUTED, initial, drafts, asked)
        )
      ).toEqual(again ? ["token"] : []);
    }
  );

  it("sends the new secret, and null for a secret that was never saved", () => {
    const drafts: Drafts = {
      ...initial,
      url: text("https://b.example.com"),
      token: {
        kind: "secret",
        set: true,
        action: { kind: "replace", value: "new" },
      },
    };

    expect(patchFields(ROUTED, initial, drafts)).toEqual({
      url: "https://b.example.com",
      token: "new",
      spare_token: null,
    });
    expect(secretsAgainProblems(i18n.t, ROUTED, initial, drafts, true)).toEqual(
      {}
    );
  });
});

describe("rebaseDrafts", () => {
  it("keeps what the admin typed and takes every other field from the latest version", () => {
    const opened = initialDrafts(ENTRY, INSTANCE);
    const typed: Drafts = { ...opened, note: { kind: "text", value: "mine" } };
    const latest = initialDrafts(ENTRY, {
      ...INSTANCE,
      fields: { ...INSTANCE.fields, note: "theirs", page_size: 75 },
    });

    const rebased = rebaseDrafts(ENTRY, opened, typed, latest);

    expect(rebased.note).toEqual({ kind: "text", value: "mine" });
    expect(rebased.page_size).toEqual({ kind: "number", value: "75" });
  });
});

describe("requiredProblems", () => {
  const entry: CatalogEntry = {
    ...ENTRY,
    fields: [
      field("token", { secret: true, required: true, title: "API Token" }),
      field("orgs", { type: "array", items: "string", required: true }),
      field("start", { format: "date", required: true, title: "Start" }),
      field("note"),
    ],
  };

  it.each([
    [
      "asks for a value in each empty required field",
      initialDrafts(entry),
      {
        token: "Enter a value.",
        orgs: "Enter a value.",
        start: "Enter a value.",
      },
    ],
    [
      "accepts a saved secret it keeps",
      {
        token: { kind: "secret", set: true, action: { kind: "keep" } },
        orgs: { kind: "list", value: ["example-org"], typed: "" },
        start: { kind: "date", value: "2026-01-01" },
        note: { kind: "text", value: "" },
      },
      {},
    ],
  ] satisfies [string, Drafts, Record<string, string>][])(
    "%s",
    (_, drafts, expected) => {
      expect(requiredProblems(i18n.t, entry, drafts)).toEqual(expected);
    }
  );
});

describe("saveRefusal", () => {
  const problem = (status: number, context: unknown, detail = "Refused.") =>
    new ConnectorsApiError(status, { status, detail, context });
  const conflict = (status: number, type: string) =>
    problem(status, { violations: [{ type, subject: "connector instance" }] });
  const message = (text: string) => ({ kind: "message", text });

  it("marks each field the service refused", () => {
    const error = problem(400, {
      field_violations: [
        { field: "token", description: "Enter a value." },
        { field: "display_name", description: "Enter a name." },
      ],
    });

    expect(saveRefusal(i18n.t, error, ENTRY)).toEqual({
      kind: "fields",
      problems: { token: "Enter a value.", display_name: "Enter a name." },
    });
  });

  it("shows the service reason when a refusal names no field of the form", () => {
    const error = problem(400, {
      field_violations: [{ field: "Content-Type", description: "Wrong type." }],
    });

    expect(saveRefusal(i18n.t, error, ENTRY)).toEqual(message("Wrong type."));
  });

  it("falls back to a plain sentence when the refusal holds no text", () => {
    const error = new ConnectorsApiError(400, {
      status: 400,
      detail: { text: "Refused." },
      context: {
        field_violations: [
          { field: "token", description: { text: "Enter a value." } },
          { field: "Content-Type", description: ["Wrong type."] },
        ],
      },
    });

    expect(saveRefusal(i18n.t, error, ENTRY)).toEqual(
      message("Could not save. Try again.")
    );
  });

  it.each([
    {
      error: conflict(409, "DISPLAY_NAME_IN_USE"),
      refusal: {
        kind: "fields",
        problems: {
          display_name: "Another Example connector uses this name.",
        },
      },
    },
    {
      error: conflict(409, "SOURCE_ID_IN_USE"),
      refusal: message("Could not save. Try again."),
    },
    {
      error: conflict(409, "INSTANCE_LIMIT"),
      refusal: message(
        "You can have 20 connectors at most. Remove one to add another."
      ),
    },
    {
      error: conflict(409, "READ_ONLY"),
      refusal: message(
        "Your operator manages this connector. Ask them to change it."
      ),
    },
    { error: conflict(412, "STALE"), refusal: { kind: "stale" } },
    {
      error: conflict(428, "REQUIRED"),
      refusal: message("Reload the page and try again."),
    },
    {
      error: problem(503, {}),
      refusal: message(
        "Connector changes are not available now. Try again in a few minutes."
      ),
    },
    { error: problem(500, {}), refusal: message("Could not save. Try again.") },
    {
      error: new TypeError("offline"),
      refusal: message("Could not save. Try again."),
    },
  ])(
    "answers $error.message with a plain sentence in its place",
    ({ error, refusal }) => {
      expect(saveRefusal(i18n.t, error, ENTRY)).toEqual(refusal);
    }
  );
});
