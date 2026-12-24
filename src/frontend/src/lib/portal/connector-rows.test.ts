import { expect, it } from "vitest";

import type {
  ConnectorAction,
  ConnectorHealth,
  InstanceStatus,
} from "@/api/connector-health-client";
import type {
  CatalogEntry,
  ConnectorInstance,
} from "@/api/connector-instances-client";

import i18n from "@/i18n";

import {
  bundledTitles,
  failureReason,
  joinConnectorRows,
  offeredActions,
  rowAfterRemoval,
  type ConnectorRow,
  type OfferedActions,
} from "./connector-rows";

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
    rule: "a connector with a status that only the health list has keeps its row, without a name",
    instances: [],
    rows: [health("example-tracker", "main")],
    expected: [
      {
        key: "example-tracker/main",
        title: "example-tracker",
        name: "",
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
    "Also adds Zoom Joined Meetings.",
    "This also removes Zoom Joined Meetings. Their syncs stop, and their data no longer shows in analytics.",
  ],
  [
    ["Example Calls", "Example Rooms"],
    "Also adds Example Calls and Example Rooms.",
    "This also removes Example Calls and Example Rooms. Their syncs stop, and their data no longer shows in analytics.",
  ],
])(
  "names the bundled connectors %j in the form and in the remove dialog",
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

const FULL: OfferedActions = {
  syncNow: true,
  suspension: "pause",
  edit: true,
  remove: true,
};
const HELD: OfferedActions = {
  ...FULL,
  syncNow: false,
  suspension: null,
};

it.each([
  ["working", { state: "working" }, ["sync_now", "pause"], FULL],
  [
    "failing because of a sync",
    { state: "failing", reason: "The last sync failed." },
    ["sync_now", "pause"],
    FULL,
  ],
  [
    "failing because of its settings",
    { state: "failing", reason: "GitHub refused the credentials." },
    ["pause"],
    { ...FULL, syncNow: false },
  ],
  ["checking", { state: "checking" }, ["pause"], { ...FULL, syncNow: false }],
  [
    "checking with an admin pause",
    { state: "checking" },
    ["resume"],
    { ...FULL, syncNow: false, suspension: "resume" },
  ],
  [
    "paused by an admin",
    { state: "paused", cause: "admin" },
    ["resume"],
    { ...FULL, syncNow: false, suspension: "resume" },
  ],
  [
    "paused by the operator",
    { state: "paused", cause: "operator" },
    ["pause"],
    HELD,
  ],
  [
    "paused by an upgrade",
    { state: "paused", cause: "upgrade" },
    ["resume"],
    HELD,
  ],
  [
    "a status that cannot be read",
    null,
    null,
    { ...FULL, syncNow: false, suspension: null },
  ],
] satisfies [
  string,
  InstanceStatus | null,
  ConnectorAction[] | null,
  OfferedActions,
][])(
  "offers only what the status allows: %s",
  (_case, status, actions, expected) => {
    const row: ConnectorRow = {
      ...health("github", "a", { status, actions }),
      title: "GitHub",
      name: "a",
      includedWith: null,
      instance: instance("github", "a"),
    };

    expect(offeredActions(row, CATALOG[1], true)).toEqual(expected);
    expect(offeredActions(row, CATALOG[1], false)).toEqual({
      ...expected,
      edit: false,
      remove: false,
    });
  }
);

it.each([
  [
    "an operator's connector",
    instance("github", "a", { read_only: true }),
    true,
    false,
    false,
  ],
  ["a bundled connector", null, true, false, false],
  ["a connector with no form", instance("github", "a"), false, false, true],
] as const)(
  "offers Edit and Remove only where the portal holds the settings: %s",
  (_case, own, ui_supported, edit, remove) => {
    const row: ConnectorRow = {
      ...health("github", "a", {
        status: { state: "failing", reason: "GitHub refused the credentials." },
        actions: ["pause"],
      }),
      title: "GitHub",
      name: "a",
      includedWith: null,
      instance: own,
    };

    expect(offeredActions(row, { ...CATALOG[1], ui_supported }, true)).toEqual({
      ...FULL,
      syncNow: false,
      edit,
      remove,
    });
  }
);

const failedRun = (reason: string | null, status = "failed") =>
  ({
    sync_id: "example-run",
    status,
    stages: [{ stage: "bronze", attempt: 1, status: "failed", reason }],
  }) as unknown as ConnectorHealth["latest_run"];

it.each([
  [
    "a failed step with a known reason",
    ["sync_now"],
    failedRun("airbyte_job_failed"),
    "It failed. The data load failed. If this repeats, ask your operator.",
  ],
  ["a failed step with no reason", ["sync_now"], failedRun(null), "It failed."],
  [
    "settings that fail after a failed sync",
    ["pause"],
    failedRun("airbyte_job_failed"),
    "It failed.",
  ],
  ["no recorded run", ["sync_now"], null, "It failed."],
  [
    "a bundled connector that failed, and a run of its own that did not start",
    ["sync_now"],
    failedRun("airbyte_job_failed", "not_started"),
    "It failed.",
    "succeeded",
  ],
] satisfies [
  string,
  ConnectorAction[],
  ConnectorHealth["latest_run"] | null,
  string,
  string?,
][])(
  "states why a connector fails: %s",
  (_case, actions, latest_run, text, lastSync = "failed") => {
    expect(
      failureReason({
        status: { state: "failing", reason: "It failed." },
        actions,
        latest_run,
        last_sync: { status: lastSync } as ConnectorHealth["last_sync"],
      })
    ).toBe(text);
  }
);

it("gives no failure reason for a connector that does not fail", () => {
  expect(
    failureReason({
      status: { state: "working" },
      latest_run: failedRun("airbyte_job_failed"),
    })
  ).toBeNull();
});

it("picks the row after a removed connector and its bundled ones, or the row before the last", () => {
  const zoom = instance("zoom", "b", { bundled: ["zoom-joined"] });
  const rows = joinConnectorRows(
    [instance("github", "a"), zoom, instance("zoom", "c")],
    [health("zoom", "b"), health("zoom-joined", "b")],
    CATALOG
  );

  expect(rowAfterRemoval(rows, zoom)?.source_id).toBe("c");
  expect(rowAfterRemoval(rows, instance("zoom", "c"))?.connector).toBe(
    "zoom-joined"
  );
  expect(
    rowAfterRemoval(rows.slice(0, 1), instance("github", "a"))
  ).toBeUndefined();
});
