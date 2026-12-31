import { readFileSync } from "node:fs";
import { join } from "node:path";

import { setupServer } from "msw/node";
import {
  afterAll,
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";

vi.mock("@/api/fetch-with-auth", () => ({
  fetchWithAuth: (input: string, init?: RequestInit) =>
    fetch(new URL(input, window.location.origin), init),
}));

import {
  createConnectorInstance,
  deleteConnectorInstance,
  getConnectorCatalog,
  getConnectorInstance,
  patchConnectorInstance,
  type CatalogEntry,
} from "@/api/connector-instances-client";
import { ConnectorsApiError } from "@/api/connectors-client";

import { createConnectorInstanceMocks } from "./connector-instances";

const realCatalog = JSON.parse(
  readFileSync(
    join(
      __dirname,
      "../../../backend/services/connectors/connector-catalog.json"
    ),
    "utf8"
  )
) as { connectors: CatalogEntry[] };

let mocks = createConnectorInstanceMocks();
const server = setupServer();
beforeAll(() => server.listen({ onUnhandledRequest: "error" }));
beforeEach(() => {
  mocks = createConnectorInstanceMocks();
  server.use(...mocks.handlers);
});
afterEach(() => server.resetHandlers());
afterAll(() => server.close());

async function refusal(promise: Promise<unknown>): Promise<ConnectorsApiError> {
  const error = await promise.then(
    () => null,
    (caught: unknown) => caught
  );
  if (!(error instanceof ConnectorsApiError))
    throw new Error("expected a refusal");
  return error;
}

const GITHUB_FIELDS = {
  github_token: "example-token",
  github_organizations: ["example-org"],
  github_start_date: "2026-01-01",
};

const readInstances = () =>
  Promise.all(
    mocks
      .connections()
      .filter(({ row }) => !row.included_with)
      .map(({ connector, sourceId }) =>
        getConnectorInstance({ connector, source_id: sourceId })
      )
  );

const healthOf = (sourceId: string) =>
  mocks.connections().find((entry) => entry.sourceId === sourceId);

const CONFIRMED = {
  connection: { state: "confirmed" },
  pause: null,
} as const;
const FAILED = {
  connection: { state: "failed", reason: "GitHub refused the credentials." },
  pause: null,
} as const;

describe("connector instance mocks", () => {
  it("serve the real catalog, without the test connector that the service hides by default", async () => {
    const catalog = await getConnectorCatalog();

    expect(realCatalog.connectors.map(({ name }) => name)).toContain("mock");
    expect(catalog).toEqual(
      realCatalog.connectors.filter(({ name }) => name !== "mock")
    );
  });

  it("seed a working, an operator-paused and a read-only operator connector", async () => {
    const instances = await readInstances();

    expect(
      instances.map((i) => [i.display_name, i.condition, i.read_only])
    ).toEqual([
      ["Example Corp", CONFIRMED, false],
      ["Example Shared", CONFIRMED, false],
      ["Example Ops", { ...CONFIRMED, pause: "operator" }, false],
      ["main", CONFIRMED, true],
    ]);
  });

  it("create a checking instance with no actions and serve it", async () => {
    const created = await createConnectorInstance({
      connector: "github",
      display_name: "Example Lab",
      fields: GITHUB_FIELDS,
    });

    expect(created).toMatchObject({
      connector: "github",
      source_id: expect.stringMatching(/^github-[0-9a-f]{12}$/),
      condition: { connection: { state: "checking" } },
      secret_fields: { github_token: { set: true } },
    });
    expect(created.fields).not.toHaveProperty("github_token");
    expect(await getConnectorInstance(created)).toEqual(created);
    expect(healthOf(created.source_id)?.actions).toEqual([]);
  });

  it("refuse a create with a missing required field, naming the field", async () => {
    const error = await refusal(
      createConnectorInstance({
        connector: "github",
        display_name: "Example Lab",
        fields: {
          github_organizations: ["example-org"],
          github_start_date: "2026-01-01",
        },
      })
    );

    expect(error.status).toBe(400);
    expect(error.body).toMatchObject({
      context: { field_violations: [{ field: "github_token" }] },
    });
  });

  it.each([
    {
      rule: "a second instance with the same name",
      name: "Example Corp",
      code: "DISPLAY_NAME_IN_USE",
    },
    {
      rule: "a name that differs only in capitals and outer spaces",
      name: "  EXAMPLE corp ",
      code: "DISPLAY_NAME_IN_USE",
    },
    {
      rule: "an instance past the limit",
      name: "Over limit",
      code: "INSTANCE_LIMIT",
    },
  ])("refuse $rule with its code", async ({ name, code }) => {
    const error = await refusal(
      createConnectorInstance({
        connector: "github",
        display_name: name,
        fields: GITHUB_FIELDS,
      })
    );

    expect(error.status).toBe(409);
    expect(error.body).toMatchObject({
      context: { violations: [{ type: code }] },
    });
  });

  it.each([
    {
      rule: "another connector type has the name",
      connector: "github",
      display_name: "Example Shared",
      fields: GITHUB_FIELDS,
    },
    {
      rule: "only an operator connector has the name",
      connector: "zoom",
      display_name: "main",
      fields: {
        zoom_account_id: "example-account",
        zoom_client_id: "example-client",
        zoom_client_secret: "example-secret",
      },
    },
  ])("create an instance when $rule", async ({ rule: _rule, ...body }) => {
    await expect(createConnectorInstance(body)).resolves.toMatchObject({
      connector: body.connector,
      display_name: body.display_name,
    });
  });

  it("refuse a rename to the name of another instance, but let an instance change the capitals of its own", async () => {
    const lab = await createConnectorInstance({
      connector: "github",
      display_name: "Example Lab",
      fields: GITHUB_FIELDS,
    });

    const error = await refusal(
      patchConnectorInstance(lab, { display_name: " example CORP" })
    );
    expect(error.status).toBe(409);
    expect(error.body).toMatchObject({
      context: { violations: [{ type: "DISPLAY_NAME_IN_USE" }] },
    });
    await expect(
      patchConnectorInstance(lab, { display_name: "EXAMPLE LAB" })
    ).resolves.toMatchObject({ display_name: "EXAMPLE LAB" });
  });

  it("refuse a change made against an old revision", async () => {
    const [instance] = await readInstances();
    if (!instance?.revision) throw new Error("no writable instance");
    await patchConnectorInstance(instance, { display_name: "Renamed" });

    const error = await refusal(
      patchConnectorInstance(instance, { display_name: "Again" })
    );
    expect(error.status).toBe(412);
  });

  it("let another admin change the shared instance first, once", async () => {
    const shared = (await readInstances()).find(
      (i) => i.display_name === "Example Shared"
    );
    if (!shared) throw new Error("no shared instance");

    expect(
      (await refusal(patchConnectorInstance(shared, { display_name: "Mine" })))
        .status
    ).toBe(412);
    const latest = (await readInstances()).find(
      (i) => i.source_id === shared.source_id
    );
    if (!latest) throw new Error("no shared instance");
    expect(latest.fields.jira_email).toBe("other-admin@example.com");
    await expect(
      patchConnectorInstance(latest, { display_name: "Mine" })
    ).resolves.toMatchObject({ display_name: "Mine" });
  });

  it("refuse a change to an operator instance", async () => {
    const operator = (await readInstances()).find((i) => i.read_only);
    if (!operator) throw new Error("no operator instance");

    const error = await refusal(
      patchConnectorInstance(operator, { display_name: "Mine" })
    );
    expect(error.status).toBe(409);
  });

  it("refuse a changed address that does not send the saved secret again", async () => {
    const created = await createConnectorInstance({
      connector: "jira",
      display_name: "Example Tracker",
      fields: {
        jira_instance_url: "https://tracker.example.com",
        jira_email: "admin@example.com",
        jira_api_token: "example-token",
      },
    });

    const error = await refusal(
      patchConnectorInstance(created, {
        fields: { jira_instance_url: "https://other.example.com" },
      })
    );
    expect(error.body).toMatchObject({
      context: { field_violations: [{ field: "jira_api_token" }] },
    });
    await expect(
      patchConnectorInstance(created, {
        fields: {
          jira_instance_url: "https://other.example.com",
          jira_api_token: "example-token",
        },
      })
    ).resolves.toMatchObject({
      condition: { connection: { state: "checking" } },
    });
  });

  it("refuse a changed switch that decides where the password goes, when the password is not sent again", async () => {
    const created = await createConnectorInstance({
      connector: "active-directory",
      display_name: "Example Directory",
      fields: {
        ad_server_host: "dc.example.com",
        ad_search_base: "dc=example,dc=com",
        ad_bind_dn: "cn=reader,dc=example,dc=com",
        ad_bind_password: "example-password",
      },
    });

    const error = await refusal(
      patchConnectorInstance(created, { fields: { ad_use_ssl: false } })
    );
    expect(error.body).toMatchObject({
      context: { field_violations: [{ field: "ad_bind_password" }] },
    });
  });

  it("apply a merge patch: keep an absent secret, clear a null field, and start a new check", async () => {
    const created = await createConnectorInstance({
      connector: "jira",
      display_name: "Example Tracker",
      fields: {
        jira_instance_url: "https://tracker.example.com",
        jira_email: "admin@example.com",
        jira_api_token: "example-token",
        jira_story_points_field_id: "customfield_1",
      },
    });

    const changed = await patchConnectorInstance(created, {
      fields: {
        jira_start_date: "2026-01-01",
        jira_story_points_field_id: null,
      },
    });

    expect(changed.condition.connection).toEqual({ state: "checking" });
    expect(changed.revision).not.toBe(created.revision);
    expect(changed.secret_fields.jira_api_token).toEqual({ set: true });
    expect(changed.fields).toEqual({
      jira_instance_url: "https://tracker.example.com",
      jira_email: "admin@example.com",
      jira_start_date: "2026-01-01",
    });
  });

  it("hold the sync job of a working instance whose change fails its check", async () => {
    const corp = (await readInstances()).find(
      (i) => i.display_name === "Example Corp"
    );
    if (!corp) throw new Error("no instance");

    await patchConnectorInstance(corp, {
      fields: { github_token: "bad-token" },
    });

    mocks.finishChecks();
    expect(healthOf(corp.source_id)).toMatchObject({
      row: { condition: FAILED },
      actions: ["pause"],
      unapplied: true,
    });
  });

  it("remove an instance", async () => {
    const [instance] = await readInstances();
    if (!instance) throw new Error("no instance");

    await deleteConnectorInstance(instance);

    expect(await readInstances()).not.toContainEqual(instance);
  });

  it("settle a check: confirmed with actions, or failed with a reason when a secret holds the word bad", async () => {
    const add = (display_name: string, github_token: string) =>
      createConnectorInstance({
        connector: "github",
        display_name,
        fields: { ...GITHUB_FIELDS, github_token },
      });
    const ok = await add("Example Good", "example-token");
    const bad = await add("Example Bad", "bad-token");

    mocks.finishChecks();

    expect(healthOf(ok.source_id)).toMatchObject({
      row: { condition: CONFIRMED },
      actions: ["sync_now", "pause"],
    });
    expect(healthOf(bad.source_id)).toMatchObject({
      row: { condition: FAILED },
      actions: [],
    });
  });

  it("give a bundled connector its own connection with its own pause", async () => {
    const paused = new Set(["zoom-joined/main"]);
    mocks = createConnectorInstanceMocks((connector, sourceId) =>
      paused.has(`${connector}/${sourceId}`)
    );

    expect(
      mocks
        .connections()
        .filter((c) => c.sourceId === "main")
        .map((c) => [c.connector, c.row.condition.pause, c.actions])
    ).toEqual([
      ["zoom", null, ["sync_now", "pause"]],
      ["zoom-joined", "admin", ["resume"]],
    ]);
  });
});
