import { expect, it } from "vitest";

import type { ConnectorHealth } from "@/api/connector-health-client";
import type {
  CatalogEntry,
  ConnectorInstance,
} from "@/api/connector-instances-client";

import i18n from "@/i18n";

import { bundledTitles, joinConnectorRows } from "./connector-rows";

const CATALOG: CatalogEntry[] = [
  {
    name: "zoom",
    title: "Zoom",
    area: "collaboration",
    schedule: [],
    ui_supported: true,
    bundled_connectors: [
      { name: "zoom-joined", title: "Zoom Joined Meetings" },
    ],
    fields: [],
  },
  {
    name: "github",
    title: "GitHub",
    area: "git",
    schedule: [],
    ui_supported: true,
    bundled_connectors: [],
    fields: [],
  },
];

const instance = (
  connector: string,
  source_id: string,
  rest: Partial<ConnectorInstance> = {}
): ConnectorInstance => ({
  connector,
  source_id,
  display_name: `Example ${source_id}`,
  managed_by: "connectors-api",
  read_only: false,
  revision: "1",
  fields: {},
  secret_fields: {},
  bundled: [],
  status: { state: "working" },
  actions: ["sync_now", "pause"],
  created_by: null,
  created_at: null,
  updated_by: null,
  updated_at: null,
  ...rest,
});

const health = (
  connector: string,
  source_id: string,
  rest: Partial<ConnectorHealth> = {}
): ConnectorHealth => ({
  connector,
  source_id,
  tenant_id: "00000000-0000-4000-8000-000000000001",
  configured: true,
  status: { state: "working" },
  actions: ["sync_now", "pause"],
  last_sync: { job_id: `job-${connector}`, status: "succeeded" },
  ...rest,
});

it.each([
  {
    rule: "a connector added a moment ago has a row before it has a health row",
    instances: [
      instance("github", "a", { status: { state: "checking" }, actions: [] }),
    ],
    rows: [],
    expected: [
      {
        key: "github/a",
        title: "GitHub",
        name: "Example a",
        state: "checking",
        actions: [],
        sync: null,
        editable: true,
        included: null,
      },
    ],
  },
  {
    rule: "a row shows the status of the instance and the last sync of its health row",
    instances: [
      instance("github", "a", {
        status: { state: "checking" },
        actions: ["pause"],
      }),
    ],
    rows: [health("github", "a")],
    expected: [
      {
        key: "github/a",
        title: "GitHub",
        name: "Example a",
        state: "checking",
        actions: ["pause"],
        sync: "job-github",
        editable: true,
        included: null,
      },
    ],
  },
  {
    rule: "a bundled connector has its own row with its own status, after its main connector",
    instances: [
      instance("zoom", "a", { bundled: ["zoom-joined"] }),
      instance("github", "b"),
    ],
    rows: [
      health("github", "b"),
      health("zoom-joined", "a", {
        status: { state: "paused", cause: "admin" },
        actions: ["resume"],
      }),
      health("zoom", "a"),
    ],
    expected: [
      {
        key: "github/b",
        title: "GitHub",
        name: "Example b",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: "job-github",
        editable: true,
        included: null,
      },
      {
        key: "zoom/a",
        title: "Zoom",
        name: "Example a",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: "job-zoom",
        editable: true,
        included: null,
      },
      {
        key: "zoom-joined/a",
        title: "Zoom Joined Meetings",
        name: "Example a",
        state: "paused",
        actions: ["resume"],
        sync: "job-zoom-joined",
        editable: false,
        included: "Zoom",
      },
    ],
  },
  {
    rule: "an operator connector called main has no name, and neither has its bundled one",
    instances: [
      instance("zoom", "main", {
        display_name: "main",
        managed_by: "operator",
        read_only: true,
        bundled: ["zoom-joined"],
      }),
    ],
    rows: [health("zoom-joined", "main")],
    expected: [
      {
        key: "zoom/main",
        title: "Zoom",
        name: "",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: null,
        editable: true,
        included: null,
      },
      {
        key: "zoom-joined/main",
        title: "Zoom Joined Meetings",
        name: "",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: "job-zoom-joined",
        editable: false,
        included: "Zoom",
      },
    ],
  },
  {
    rule: "another operator source id and an admin's connector called main keep their names",
    instances: [
      instance("github", "second", {
        display_name: "second",
        managed_by: "operator",
        read_only: true,
      }),
      instance("zoom", "zoom-main", { display_name: "main" }),
    ],
    rows: [],
    expected: [
      {
        key: "github/second",
        title: "GitHub",
        name: "second",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: null,
        editable: true,
        included: null,
      },
      {
        key: "zoom/zoom-main",
        title: "Zoom",
        name: "main",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: null,
        editable: true,
        included: null,
      },
    ],
  },
  {
    rule: "a bundled connector waits for its health row",
    instances: [instance("zoom", "a", { bundled: ["zoom-joined"] })],
    rows: [],
    expected: [
      {
        key: "zoom/a",
        title: "Zoom",
        name: "Example a",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: null,
        editable: true,
        included: null,
      },
    ],
  },
  {
    rule: "a connector with a status that only the health list has keeps its row, named by its source",
    instances: [],
    rows: [health("example-tracker", "main")],
    expected: [
      {
        key: "example-tracker/main",
        title: "example-tracker",
        name: "main",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: "job-example-tracker",
        editable: false,
        included: null,
      },
    ],
  },
  {
    rule: "a health row with no status and no instance is a removed connector and has no row",
    instances: [],
    rows: [
      health("github", "gone", {
        status: null,
        actions: null,
        configured: false,
      }),
    ],
    expected: [],
  },
  {
    rule: "a health row that omits the status has no row, whatever its actions",
    instances: [],
    rows: [
      health("github", "gone", { status: undefined, actions: ["sync_now"] }),
    ],
    expected: [],
  },
  {
    rule: "rows sort by connector title, then name, with each bundled row under its main one",
    instances: [
      instance("zoom", "b", { bundled: ["zoom-joined"] }),
      instance("github", "z", { display_name: "beta" }),
      instance("github", "y", { display_name: "Alpha" }),
    ],
    rows: [health("zoom-joined", "b")],
    expected: [
      {
        key: "github/y",
        title: "GitHub",
        name: "Alpha",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: null,
        editable: true,
        included: null,
      },
      {
        key: "github/z",
        title: "GitHub",
        name: "beta",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: null,
        editable: true,
        included: null,
      },
      {
        key: "zoom/b",
        title: "Zoom",
        name: "Example b",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: null,
        editable: true,
        included: null,
      },
      {
        key: "zoom-joined/b",
        title: "Zoom Joined Meetings",
        name: "Example b",
        state: "working",
        actions: ["sync_now", "pause"],
        sync: "job-zoom-joined",
        editable: false,
        included: "Zoom",
      },
    ],
  },
])("$rule", ({ instances, rows, expected }) => {
  const joined = joinConnectorRows(instances, rows, CATALOG);

  expect(
    joined.map((row) => ({
      key: `${row.connector}/${row.source_id}`,
      title: row.title,
      name: row.name,
      state: row.status?.state,
      actions: row.actions,
      sync: row.last_sync?.job_id ?? null,
      editable: row.instance !== null,
      included: row.includedWith,
    }))
  ).toEqual(expected);
});

it.each([
  [
    ["Zoom Joined Meetings"],
    "Also adds Zoom Joined Meetings, with its own status and syncs.",
    "Zoom Joined Meetings is removed too.",
  ],
  [
    ["Example Calls", "Example Rooms"],
    "Also adds Example Calls and Example Rooms, each with its own status and syncs.",
    "Example Calls and Example Rooms are removed too.",
  ],
])(
  "names the bundled connectors %j in one sentence",
  (titles, adds, removes) => {
    const entry = {
      ...CATALOG[0],
      bundled_connectors: titles.map((title) => ({ name: title, title })),
    };

    expect(i18n.t("connectors.manage.includes", bundledTitles(entry))).toBe(
      adds
    );
    expect(i18n.t("connectors.manage.removes_too", bundledTitles(entry))).toBe(
      removes
    );
  }
);
