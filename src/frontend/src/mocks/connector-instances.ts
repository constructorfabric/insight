import { http, HttpResponse } from "msw";

import type {
  ConnectorAction,
  InstanceStatus,
} from "@/api/connector-health-client";
import type {
  CatalogEntry,
  ConnectorInstance,
  CreateInstanceBody,
  JsonValue,
  PatchInstanceBody,
} from "@/api/connector-instances-client";
import { CONNECTORS_BASE } from "@/api/connectors-client";
import { OWNER_ROLE_ID } from "@/queries/identity-me";
import { CALLER_ROLES } from "./admin-assignments";
import { MOCK_CATALOG } from "./connector-catalog";
import type { SyncOutcome } from "./connector-sync-demo";

const INSTANCES = `${CONNECTORS_BASE}/connectors`;
const INSTANCE = `${INSTANCES}/:connector/:sourceId`;
const CHECK_MS = 4_000;
const INSTANCE_LIMIT = 20;
const REFUSED_SECRET = "bad";
const SYNC_FAILED = "The last sync failed.";
const OVER_LIMIT_NAME = "over limit";
const SEND_AGAIN = "The address or account changed. Enter this value again.";

type Check =
  | { kind: "checking"; dueAt: number }
  | { kind: "passed" }
  | { kind: "failed"; reason: string };

interface Stored {
  instance: Omit<ConnectorInstance, "status" | "actions">;
  secrets: Record<string, string>;
  check: Check;
  provisioned: boolean;
  unapplied: boolean;
  operatorPause: boolean;
  changedByOtherAdmin?: Record<string, JsonValue>;
}

export interface MockConnection {
  connector: string;
  sourceId: string;
  createdAt: number;
  cron: string;
  status: InstanceStatus;
  actions: ConnectorAction[];
  unapplied: boolean;
}

type Violation = { field: string; description: string };

function problem(
  status: number,
  detail: string,
  context: Record<string, unknown> = {}
) {
  return HttpResponse.json(
    {
      type: "urn:example:connector-instance-error",
      title: "Connector instance request refused",
      detail,
      status,
      context,
    },
    { status, headers: { "Content-Type": "application/problem+json" } }
  );
}

const fieldProblem = (violations: Violation[]) =>
  problem(400, "Some fields need a change.", {
    field_violations: violations.map((violation) => ({
      ...violation,
      reason: "INVALID",
    })),
  });

const nameInUse = () =>
  conflict(
    409,
    "DISPLAY_NAME_IN_USE",
    "Another connector of this type uses this name."
  );

const conflict = (status: number, code: string, description: string) =>
  problem(status, description, {
    violations: [{ type: code, subject: "connector instance", description }],
  });

const generateSourceId = (connector: string) =>
  `${connector}-${crypto.randomUUID().replaceAll("-", "").slice(0, 12)}`;

const comparableName = (name: string) =>
  name.trim().toLowerCase().replaceAll("ς", "σ");

function isEmpty(value: JsonValue | undefined): boolean {
  return (
    value === undefined ||
    value === null ||
    (typeof value === "string" && value.trim() === "") ||
    (Array.isArray(value) && value.length === 0)
  );
}

function typeProblem(
  field: CatalogEntry["fields"][number],
  value: JsonValue
): string | null {
  switch (field.type) {
    case "string":
      if (typeof value !== "string") return "Enter text.";
      if (field.format === "date" && !/^\d{4}-\d{2}-\d{2}$/.test(value))
        return "Enter a date.";
      if (field.network === "url" && !value.startsWith("https://"))
        return "Enter an https address.";
      return null;
    case "integer":
      return Number.isInteger(value) ? null : "Enter a whole number.";
    case "boolean":
      return typeof value === "boolean" ? null : "Choose yes or no.";
    case "array":
      return Array.isArray(value) ? null : "Enter a list.";
  }
}

function validate(
  entry: CatalogEntry,
  fields: Record<string, JsonValue>
): Violation[] {
  const known = new Set(entry.fields.map((field) => field.key));
  const unknown = Object.keys(fields)
    .filter((key) => !known.has(key))
    .map((key) => ({
      field: key,
      description: "Not a field of this connector.",
    }));
  const invalid = entry.fields.flatMap((field) => {
    const value = fields[field.key];
    if (isEmpty(value))
      return field.required
        ? [{ field: field.key, description: "Enter a value." }]
        : [];
    const description = typeProblem(field, value);
    return description === null ? [] : [{ field: field.key, description }];
  });
  return [...unknown, ...invalid];
}

function sendAgain(
  entry: CatalogEntry,
  stored: Record<string, JsonValue>,
  patch: Record<string, JsonValue | null>
): Violation[] {
  const moved = entry.fields.some(
    (field) =>
      (field.network != null || field.credential_route) &&
      field.key in patch &&
      JSON.stringify(patch[field.key]) !==
        JSON.stringify(stored[field.key] ?? null)
  );
  if (!moved) return [];
  return entry.fields
    .filter((field) => field.secret && !(field.key in patch))
    .map((field) => ({ field: field.key, description: SEND_AGAIN }));
}

function split(entry: CatalogEntry, fields: Record<string, JsonValue>) {
  const plain: Record<string, JsonValue> = {};
  const secrets: Record<string, string> = {};
  for (const field of entry.fields) {
    const value = fields[field.key];
    if (isEmpty(value)) continue;
    if (field.secret) secrets[field.key] = String(value);
    else plain[field.key] = value;
  }
  return { plain, secrets };
}

function secretFields(entry: CatalogEntry, secrets: Record<string, string>) {
  return Object.fromEntries(
    entry.fields
      .filter((field) => field.secret)
      .map((field) => [field.key, { set: field.key in secrets }])
  );
}

function seed(): Stored[] {
  const at = new Date(Date.now() - 3 * 86_400_000).toISOString();
  const instance = (
    rest: Pick<
      ConnectorInstance,
      "connector" | "source_id" | "display_name" | "fields" | "secret_fields"
    > &
      Partial<ConnectorInstance>
  ): Stored["instance"] => ({
    managed_by: "connectors-api",
    read_only: false,
    revision: "101",
    bundled: [],
    created_by: "admin@example.com",
    created_at: at,
    updated_by: "admin@example.com",
    updated_at: at,
    ...rest,
  });
  const working = {
    check: { kind: "passed" },
    provisioned: true,
    unapplied: false,
  } as const;
  return [
    {
      ...working,
      operatorPause: false,
      instance: instance({
        connector: "github",
        source_id: "github-example-corp",
        display_name: "Example Corp",
        fields: {
          github_organizations: ["example-org"],
          github_start_date: "2026-01-01",
        },
        secret_fields: { github_token: { set: true } },
      }),
      secrets: { github_token: "example-token" },
    },
    {
      ...working,
      operatorPause: false,
      changedByOtherAdmin: { jira_email: "other-admin@example.com" },
      instance: instance({
        connector: "jira",
        source_id: "jira-example-shared",
        display_name: "Example Shared",
        revision: "102",
        fields: {
          jira_instance_url: "https://tracker.example.com",
          jira_email: "admin@example.com",
        },
        secret_fields: { jira_api_token: { set: true } },
      }),
      secrets: { jira_api_token: "example-token" },
    },
    {
      ...working,
      operatorPause: true,
      instance: instance({
        connector: "jira",
        source_id: "jira-example-ops",
        display_name: "Example Ops",
        revision: "103",
        fields: {
          jira_instance_url: "https://ops.example.com",
          jira_email: "ops@example.com",
        },
        secret_fields: { jira_api_token: { set: true } },
      }),
      secrets: { jira_api_token: "example-token" },
    },
    {
      ...working,
      operatorPause: false,
      instance: instance({
        connector: "zoom",
        source_id: "main",
        display_name: "main",
        managed_by: "operator",
        read_only: true,
        revision: null,
        bundled: ["zoom-joined"],
        fields: {
          zoom_account_id: "example-account",
          zoom_client_id: "example-client",
        },
        secret_fields: { zoom_client_secret: { set: true } },
        created_by: null,
        created_at: null,
        updated_by: null,
        updated_at: null,
      }),
      secrets: { zoom_client_secret: "example-secret" },
    },
  ];
}

export function createConnectorInstanceMocks(
  adminPaused: (connector: string, sourceId: string) => boolean = () => false,
  lastSync: (
    connector: string,
    sourceId: string,
    createdAt: number
  ) => SyncOutcome | null = () => null,
  startFirstSync: (
    connection: Pick<MockConnection, "connector" | "sourceId" | "createdAt">
  ) => void = () => {},
  isOwner: () => boolean = () =>
    CALLER_ROLES.some(({ role_id }) => role_id === OWNER_ROLE_ID)
) {
  const store = new Map<string, Stored>();
  const key = (connector: string, sourceId: string) =>
    `${connector}/${sourceId}`;
  for (const stored of seed())
    store.set(
      key(stored.instance.connector, stored.instance.source_id),
      stored
    );
  let revision = 200;

  const entryOf = (connector: string) =>
    MOCK_CATALOG.find((entry) => entry.name === connector);
  const isNameInUse = (connector: string, sourceId: string, name: string) =>
    [...store.values()].some(
      ({ instance }) =>
        instance.managed_by === "connectors-api" &&
        instance.connector === connector &&
        instance.source_id !== sourceId &&
        comparableName(instance.display_name) === comparableName(name)
    );
  const createdAt = (stored: Stored) =>
    Date.parse(stored.instance.created_at ?? "") || 0;

  function settle(stored: Stored, now: number) {
    if (stored.check.kind !== "checking" || stored.check.dueAt > now) return;
    const refused = Object.values(stored.secrets).some((secret) =>
      secret.includes(REFUSED_SECRET)
    );
    const title = entryOf(stored.instance.connector)?.title;
    stored.check = refused
      ? { kind: "failed", reason: `${title} refused the credentials.` }
      : { kind: "passed" };
    stored.unapplied = refused && stored.provisioned;
    if (refused || stored.provisioned) return;
    stored.provisioned = true;
    for (const connector of [
      stored.instance.connector,
      ...stored.instance.bundled,
    ])
      startFirstSync({
        connector,
        sourceId: stored.instance.source_id,
        createdAt: createdAt(stored),
      });
  }

  function statusOf(stored: Stored, connector: string): InstanceStatus {
    const { check } = stored;
    if (check.kind === "checking") return { state: "checking" };
    if (check.kind === "failed")
      return { state: "failing", reason: check.reason };
    if (stored.operatorPause) return { state: "paused", cause: "operator" };
    if (adminPaused(connector, stored.instance.source_id))
      return { state: "paused", cause: "admin" };
    const sync = lastSync(
      connector,
      stored.instance.source_id,
      createdAt(stored)
    );
    if (sync === "failed") return { state: "failing", reason: SYNC_FAILED };
    return { state: "working" };
  }

  function actionsOf(stored: Stored, connector: string): ConnectorAction[] {
    if (!stored.provisioned) return [];
    const pause: ConnectorAction = adminPaused(
      connector,
      stored.instance.source_id
    )
      ? "resume"
      : "pause";
    const { state } = statusOf(stored, connector);
    const syncs =
      state === "working" ||
      (state === "failing" && stored.check.kind === "passed");
    return syncs ? ["sync_now", pause] : [pause];
  }

  const view = (stored: Stored): ConnectorInstance => ({
    ...stored.instance,
    status: statusOf(stored, stored.instance.connector),
    actions: actionsOf(stored, stored.instance.connector),
  });

  function list(now = Date.now()) {
    for (const stored of store.values()) settle(stored, now);
    return [...store.values()].map(view);
  }

  function connections(): MockConnection[] {
    list();
    return [...store.values()].flatMap((stored) =>
      [stored.instance.connector, ...stored.instance.bundled].map(
        (connector) => ({
          connector,
          sourceId: stored.instance.source_id,
          createdAt: createdAt(stored),
          cron: entryOf(stored.instance.connector)?.schedule[0] ?? "0 3 * * *",
          status: statusOf(stored, connector),
          actions: actionsOf(stored, connector),
          unapplied: stored.unapplied,
        })
      )
    );
  }

  function written(
    stored: Stored,
    entry: CatalogEntry,
    plain: Record<string, JsonValue>,
    status: 200 | 201
  ) {
    const now = new Date();
    revision += 1;
    stored.instance = {
      ...stored.instance,
      revision: String(revision),
      fields: plain,
      secret_fields: secretFields(entry, stored.secrets),
      updated_by: "admin@example.com",
      updated_at: now.toISOString(),
    };
    stored.check = { kind: "checking", dueAt: now.getTime() + CHECK_MS };
    return HttpResponse.json(
      { ...view(stored), actions: [] },
      {
        status,
        headers: { ETag: `"${stored.instance.revision}"` },
      }
    );
  }

  const notOwner = () =>
    problem(403, "Only an owner can add, change or remove a connector.");

  function writable(request: Request, params: Record<string, unknown>) {
    if (!isOwner()) return { refusal: notOwner() };
    const stored = store.get(
      key(String(params.connector), String(params.sourceId))
    );
    if (!stored)
      return { refusal: problem(404, "The connector was not found.") };
    if (stored.instance.read_only)
      return {
        refusal: conflict(
          409,
          "READ_ONLY",
          "Your operator manages this connector. Only your operator can change or remove it."
        ),
      };
    const match = request.headers.get("If-Match");
    if (match === null)
      return {
        refusal: conflict(
          428,
          "REQUIRED",
          "Send the ETag of the instance in If-Match."
        ),
      };
    if (stored.changedByOtherAdmin) {
      revision += 1;
      stored.instance = {
        ...stored.instance,
        revision: String(revision),
        fields: { ...stored.instance.fields, ...stored.changedByOtherAdmin },
      };
      stored.changedByOtherAdmin = undefined;
    }
    if (match !== `"${stored.instance.revision}"`)
      return {
        refusal: conflict(
          412,
          "STALE",
          "The connector instance changed after it was read. Reload it and try again."
        ),
      };
    return { stored };
  }

  const handlers = [
    http.get(`${CONNECTORS_BASE}/connector-catalog`, () =>
      HttpResponse.json({ connectors: MOCK_CATALOG })
    ),
    http.get(INSTANCES, () => HttpResponse.json({ instances: list() })),
    http.post(INSTANCES, async ({ request }) => {
      if (!isOwner()) return notOwner();
      const body = (await request.json()) as CreateInstanceBody;
      const entry = entryOf(body.connector);
      if (!entry?.ui_supported)
        return problem(400, "This connector is not offered here.");
      const name = body.display_name.trim();
      const violations = [
        ...(name === ""
          ? [{ field: "display_name", description: "Enter a name." }]
          : []),
        ...validate(entry, body.fields),
      ];
      if (violations.length > 0) return fieldProblem(violations);
      const sourceId = generateSourceId(entry.name);
      if (isNameInUse(entry.name, sourceId, name)) return nameInUse();
      if (
        store.size >= INSTANCE_LIMIT ||
        name.toLowerCase().startsWith(OVER_LIMIT_NAME)
      )
        return conflict(
          409,
          "INSTANCE_LIMIT",
          "You cannot add more connectors. Remove one first."
        );
      const { plain, secrets } = split(entry, body.fields);
      const at = new Date().toISOString();
      const stored: Stored = {
        instance: {
          connector: entry.name,
          source_id: sourceId,
          display_name: name,
          managed_by: "connectors-api",
          read_only: false,
          revision: null,
          fields: {},
          secret_fields: {},
          bundled: entry.bundled_connectors.map((bundled) => bundled.name),
          created_by: "admin@example.com",
          created_at: at,
          updated_by: null,
          updated_at: at,
        },
        secrets,
        check: { kind: "checking", dueAt: 0 },
        provisioned: false,
        unapplied: false,
        operatorPause: false,
      };
      store.set(key(entry.name, sourceId), stored);
      return written(stored, entry, plain, 201);
    }),
    http.patch(INSTANCE, async ({ request, params }) => {
      const { stored, refusal } = writable(request, params);
      if (!stored) return refusal;
      const entry = entryOf(stored.instance.connector);
      if (!entry) return problem(409, "This connector is no longer offered.");
      const body = (await request.json()) as PatchInstanceBody;
      const patch = body.fields ?? {};
      const again = sendAgain(entry, stored.instance.fields, patch);
      if (again.length > 0) return fieldProblem(again);
      const merged: Record<string, JsonValue> = {
        ...stored.instance.fields,
        ...stored.secrets,
      };
      for (const [field, value] of Object.entries(patch)) {
        if (value === null) delete merged[field];
        else merged[field] = value;
      }
      const violations = validate(entry, merged);
      if (violations.length > 0) return fieldProblem(violations);
      if (
        body.display_name !== undefined &&
        comparableName(body.display_name) !==
          comparableName(stored.instance.display_name) &&
        isNameInUse(entry.name, stored.instance.source_id, body.display_name)
      )
        return nameInUse();
      const { plain, secrets } = split(entry, merged);
      stored.secrets = secrets;
      if (body.display_name !== undefined)
        stored.instance = {
          ...stored.instance,
          display_name: body.display_name.trim(),
        };
      return written(stored, entry, plain, 200);
    }),
    http.delete(INSTANCE, ({ request, params }) => {
      const { stored, refusal } = writable(request, params);
      if (!stored) return refusal;
      store.delete(key(stored.instance.connector, stored.instance.source_id));
      return new HttpResponse(null, { status: 204 });
    }),
  ];

  return {
    handlers,
    connections,
    finishChecks: () => void list(Number.POSITIVE_INFINITY),
  };
}
