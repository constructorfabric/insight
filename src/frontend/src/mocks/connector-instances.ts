import { http, HttpResponse } from "msw";

import type {
  CatalogEntry,
  ConnectorInstance,
  CreateInstanceBody,
  JsonValue,
  PatchInstanceBody,
} from "@/api/connector-instances-client";
import { CONNECTORS_BASE } from "@/api/connectors-client";
import { MOCK_CATALOG } from "./connector-catalog";

const INSTANCES = `${CONNECTORS_BASE}/connectors`;
const INSTANCE = `${INSTANCES}/:connector/:sourceId`;
const CHECK_MS = 8_000;
const INSTANCE_LIMIT = 20;
const FAILING_TOKEN = "wrong";

interface Stored {
  instance: ConnectorInstance;
  secrets: Record<string, string>;
  checkDueAt: number;
}

type Violation = { field: string; description: string };

function problem(status: number, detail: string, violations: Violation[] = []) {
  return HttpResponse.json(
    {
      type: "urn:example:connector-instance-error",
      title: "Connector instance request refused",
      detail,
      status,
      context: { field_violations: violations },
    },
    { status, headers: { "Content-Type": "application/problem+json" } }
  );
}

function slug(text: string): string {
  return text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
}

function isEmpty(value: JsonValue | undefined): boolean {
  return (
    value === undefined ||
    value === null ||
    (typeof value === "string" && value.trim() === "") ||
    (Array.isArray(value) && value.length === 0)
  );
}

function reconcileReadsAsListOrObject(text: string): boolean {
  try {
    const value: unknown = JSON.parse(text);
    return typeof value === "object" && value !== null;
  } catch {
    return false;
  }
}

function typeProblem(
  field: CatalogEntry["fields"][number],
  value: JsonValue
): string | null {
  switch (field.type) {
    case "string":
      if (typeof value !== "string") return "Enter text.";
      if (reconcileReadsAsListOrObject(value))
        return "Enter text that is not a JSON list or object.";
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

function seed(now: number): Stored[] {
  const at = new Date(now - 3 * 86_400_000).toISOString();
  const base = {
    reason: null,
    created_by: "admin@example.com",
    created_at: at,
    updated_by: "admin@example.com",
    updated_at: at,
  };
  return [
    {
      instance: {
        ...base,
        connector: "github",
        source_id: "github-example-corp",
        display_name: "Example Corp",
        managed_by: "connectors-api",
        read_only: false,
        revision: "101",
        fields: {
          github_organizations: ["example-org"],
          github_start_date: "2026-01-01",
        },
        secret_fields: { github_token: { set: true } },
        bundled: ["github-directory"],
        state: "pending",
      },
      secrets: { github_token: "example-token" },
      checkDueAt: now + CHECK_MS,
    },
    {
      instance: {
        ...base,
        connector: "jira",
        source_id: "jira-example-corp",
        display_name: "Example Corp",
        managed_by: "connectors-api",
        read_only: false,
        revision: "102",
        fields: {
          jira_instance_url: "https://tracker.example.com",
          jira_email: "admin@example.com",
        },
        secret_fields: { jira_api_token: { set: true } },
        bundled: [],
        state: "configured",
      },
      secrets: { jira_api_token: "example-token" },
      checkDueAt: now,
    },
    {
      instance: {
        ...base,
        connector: "github",
        source_id: "github-example-ops",
        display_name: "Example Ops",
        managed_by: "connectors-api",
        read_only: false,
        revision: "103",
        fields: {
          github_organizations: ["example-ops"],
          github_start_date: "2026-01-01",
        },
        secret_fields: { github_token: { set: true } },
        bundled: ["github-directory"],
        state: "failing",
        reason: "GitHub refused the token.",
      },
      secrets: { github_token: FAILING_TOKEN },
      checkDueAt: now,
    },
    {
      instance: {
        ...base,
        connector: "zoom",
        source_id: "main",
        display_name: "main",
        managed_by: "operator",
        read_only: true,
        revision: null,
        fields: {
          zoom_account_id: "example-account",
          zoom_client_id: "example-client",
        },
        secret_fields: { zoom_client_secret: { set: true } },
        bundled: ["zoom-joined"],
        state: "configured",
        created_by: null,
        created_at: null,
        updated_by: null,
        updated_at: null,
      },
      secrets: { zoom_client_secret: "example-secret" },
      checkDueAt: now,
    },
  ];
}

export function createConnectorInstanceMocks() {
  const store = new Map<string, Stored>();
  const key = (connector: string, sourceId: string) =>
    `${connector}/${sourceId}`;
  for (const stored of seed(Date.now()))
    store.set(
      key(stored.instance.connector, stored.instance.source_id),
      stored
    );
  let revision = 200;

  function settle(stored: Stored, now: number) {
    if (stored.instance.state !== "pending" || stored.checkDueAt > now) return;
    const refused = Object.values(stored.secrets).includes(FAILING_TOKEN);
    stored.instance = {
      ...stored.instance,
      state: refused ? "failing" : "configured",
      reason: refused ? "The service refused the token." : null,
    };
  }

  function list(now = Date.now()) {
    for (const stored of store.values()) settle(stored, now);
    return [...store.values()].map((stored) => stored.instance);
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
      state: "pending",
      reason: null,
      updated_by: "admin@example.com",
      updated_at: now.toISOString(),
    };
    stored.checkDueAt = now.getTime() + CHECK_MS;
    return HttpResponse.json(stored.instance, {
      status,
      headers: { ETag: `"${stored.instance.revision}"` },
    });
  }

  function writable(request: Request, params: Record<string, unknown>) {
    const stored = store.get(
      key(String(params.connector), String(params.sourceId))
    );
    if (!stored)
      return { refusal: problem(404, "No such connector instance.") };
    if (stored.instance.read_only)
      return { refusal: problem(409, "Your operator manages this connector.") };
    const match = request.headers.get("If-Match");
    if (match === null)
      return { refusal: problem(428, "If-Match is required.") };
    if (match !== `"${stored.instance.revision}"`)
      return {
        refusal: problem(
          412,
          "Someone changed this connector after you opened it."
        ),
      };
    return { stored };
  }

  const entryOf = (connector: string) =>
    MOCK_CATALOG.find((entry) => entry.name === connector);

  const handlers = [
    http.get(`${CONNECTORS_BASE}/connector-catalog`, () =>
      HttpResponse.json({ connectors: MOCK_CATALOG })
    ),
    http.get(INSTANCES, () => HttpResponse.json({ instances: list() })),
    http.post(INSTANCES, async ({ request }) => {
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
      if (violations.length > 0)
        return problem(400, "Some fields need a change.", violations);
      const sourceId = `${entry.name}-${slug(name)}`;
      if (store.has(key(entry.name, sourceId)))
        return problem(409, `The name ${name} is in use.`);
      if (store.size >= INSTANCE_LIMIT)
        return problem(
          409,
          `This organization has the most connectors it can have (${INSTANCE_LIMIT}).`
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
          bundled: entry.bundled_connectors,
          state: "pending",
          reason: null,
          created_by: "admin@example.com",
          created_at: at,
          updated_by: null,
          updated_at: at,
        },
        secrets,
        checkDueAt: 0,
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
      const merged: Record<string, JsonValue> = {
        ...stored.instance.fields,
        ...stored.secrets,
      };
      for (const [field, value] of Object.entries(body.fields ?? {})) {
        if (value === null) delete merged[field];
        else merged[field] = value;
      }
      const violations = validate(entry, merged);
      if (violations.length > 0)
        return problem(400, "Some fields need a change.", violations);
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
    finishChecks: () => void list(Number.POSITIVE_INFINITY),
  };
}
