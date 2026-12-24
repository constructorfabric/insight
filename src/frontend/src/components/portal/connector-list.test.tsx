import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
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

const toast = vi.hoisted(() => vi.fn());
const caller = vi.hoisted(() => ({ isOwner: true }));
const shell = vi.hoisted(() => ({ layout: "wide" as "wide" | "phone" }));

vi.mock("@/lib/portal/use-shell-layout", () => ({
  useShellLayout: () => shell.layout,
}));
vi.mock("@/api/fetch-with-auth", () => ({
  fetchWithAuth: (input: string, init?: RequestInit) =>
    fetch(new URL(input, window.location.origin), init),
}));
vi.mock("@/auth/use-auth", () => ({ useAuth: () => ({ session: null }) }));
vi.mock("@/queries/identity-me", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/queries/identity-me")>()),
  useMe: () => ({ data: undefined }),
  useIsOwner: () => caller.isOwner,
}));
vi.mock("@gears-frontx/ui-kit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@gears-frontx/ui-kit")>()),
  toast: { add: toast },
}));

import {
  createConnectorInstance,
  listConnectorInstances,
  patchConnectorInstance,
  type ConnectorInstance,
  type JsonValue,
} from "@/api/connector-instances-client";
import { CONNECTORS_BASE } from "@/api/connectors-client";
import { createConnectorMocks } from "@/mocks/connectors";
import { INSTANCES_KEY } from "@/queries/connector-instances";
import { toastsOf } from "@/test/toast";

import { ConnectorHealthPane } from "./connector-health";

let mocks = createConnectorMocks();
const server = setupServer();
beforeAll(() => server.listen({ onUnhandledRequest: "error" }));
beforeEach(() => {
  toast.mockReset();
  shell.layout = "wide";
  caller.isOwner = true;
  mocks = createConnectorMocks();
  server.use(...mocks.handlers);
});
afterEach(() => {
  server.resetHandlers();
  vi.useRealTimers();
});
afterAll(() => server.close());

function renderPage() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <ConnectorHealthPane />
    </QueryClientProvider>
  );
  return client;
}

const rowOf = (name: RegExp) => screen.findByRole("row", { name });

async function expectStatusCell(name: RegExp, state: string, detail: string) {
  const cell = within(await rowOf(name)).getAllByRole("cell")[2];
  expect(cell.textContent).toBe(state);
  const trigger = within(cell)
    .getByText(state)
    .closest<HTMLElement>("[tabindex]")!;
  await act(async () => {
    trigger.focus();
  });
  expect(await screen.findByRole("tooltip")).toHaveTextContent(detail);
  expect(trigger).toHaveAccessibleDescription(detail);
  await act(async () => {
    trigger.blur();
  });
  await waitFor(() => expect(screen.queryByRole("tooltip")).toBeNull());
}

const ONLY_INSTANCE: ConnectorInstance = {
  connector: "github",
  source_id: "github-example-corp",
  display_name: "Example Corp",
  managed_by: "connectors-api",
  read_only: false,
  revision: "1",
  fields: {},
  secret_fields: {},
  bundled: [],
  created_by: null,
  created_at: null,
  updated_by: null,
  updated_at: null,
  status: { state: "working" },
  actions: [],
};
const SYNC_FAILURE =
  "The last sync failed. A metric could not be computed. If this repeats, ask your operator.";

async function menuOf(user: UserEvent, name: RegExp) {
  await user.click(
    within(await rowOf(name)).getByRole("button", { name: /More actions/ })
  );
  return screen.findByRole("menu");
}

async function openForm(user: UserEvent, row: RegExp, title: string) {
  await user.click(
    within(await menuOf(user, row)).getByRole("menuitem", { name: "Edit" })
  );
  return screen.findByRole("dialog", { name: `Edit ${title}` });
}

async function addGitHub(user: UserEvent, name: string, token: string) {
  await user.click(
    await screen.findByRole("button", { name: "Add connector" })
  );
  const picker = await screen.findByRole("dialog", { name: "Add connector" });
  await user.click(within(picker).getByRole("button", { name: /^GitHub$/ }));
  const form = await screen.findByRole("dialog", { name: "Add GitHub" });
  await user.type(within(form).getByLabelText(/^Name/), name);
  await user.type(within(form).getByLabelText(/Access token/), token);
  await user.type(
    within(form).getByRole("combobox", { name: /Organizations/ }),
    "example-lab{Enter}"
  );
  await user.type(
    within(form).getByRole("textbox", { name: /Start date/ }),
    "2026-01-01"
  );
  await user.click(within(form).getByRole("button", { name: "Save" }));
  return form;
}

async function discard(user: UserEvent) {
  const confirm = await screen.findByRole("dialog", {
    name: "Discard your changes?",
  });
  await user.click(within(confirm).getByRole("button", { name: "Discard" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
}

async function addZoom(user: UserEvent, name: string) {
  await user.click(
    await screen.findByRole("button", { name: "Add connector" })
  );
  const picker = await screen.findByRole("dialog", { name: "Add connector" });
  await user.click(within(picker).getByRole("button", { name: /^Zoom$/ }));
  const form = await screen.findByRole("dialog", { name: "Add Zoom" });
  await user.type(within(form).getByLabelText(/^Name/), name);
  for (const label of [/Account ID/, /Client ID/, /Client secret/])
    await user.type(within(form).getByLabelText(label), "example-value");
  await user.click(within(form).getByRole("button", { name: "Save" }));
  return form;
}

async function settleChecks() {
  mocks.instances.finishChecks();
  await act(() => vi.advanceTimersByTimeAsync(6_000));
}

const fakeTimers = () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  return userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
};

describe("the connector list", () => {
  it("shows one row per connector with the status the service serves", async () => {
    renderPage();

    expect(
      within(await rowOf(/Jira\s*Example Shared/)).getByText("Working")
    ).toBeInTheDocument();
    const operatorPaused = await rowOf(/Jira\s*Example Ops/);
    await expectStatusCell(
      /Jira\s*Example Ops/,
      "Paused",
      "Paused by your operator. Ask them to resume it."
    );
    expect(
      within(operatorPaused).queryByRole("button", { name: "Sync now" })
    ).not.toBeInTheDocument();
  });

  it("shows no name for an operator connector called main, and names it by its title", async () => {
    const user = userEvent.setup();
    renderPage();

    for (const [title, note, name] of [
      ["Zoom", "Managed by your operator", /^Zoom\s*Managed by your operator/],
      [
        "Zoom Joined Meetings",
        "Included with Zoom",
        /^Zoom Joined Meetings\s*Included with Zoom/,
      ],
    ] as const) {
      const row = await rowOf(name);
      expect(within(row).getAllByRole("cell")[1].textContent).toBe(note);
      expect(
        within(row).getByRole("button", { name: `More actions for ${title}` })
      ).toBeInTheDocument();
      await user.click(within(row).getByRole("button", { name: "Sync now" }));
      const dialog = await screen.findByRole("dialog");
      expect(dialog).toHaveAccessibleDescription(
        `Start a sync outside the schedule for ${title}.`
      );
      await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    }
  });

  it("shows on a phone the connector, its name, its status and an active sync in one cell", async () => {
    shell.layout = "phone";
    const user = fakeTimers();
    renderPage();
    const row = /Jira\s*Example Shared/;

    expect(
      (await rowOf(row)).closest("table")!.querySelectorAll("thead th")
    ).toHaveLength(2);
    const cell = async () => within(await rowOf(row)).getAllByRole("cell")[0];
    expect((await cell()).textContent).toBe("JiraExample SharedWorking");

    await user.click(
      within(await rowOf(row)).getByRole("button", { name: "Sync now" })
    );
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", {
        name: "Sync now",
      })
    );
    await waitFor(async () =>
      expect((await cell()).textContent).toMatch(
        /^JiraExample SharedWorkingQueued \d+s$/
      )
    );
    await act(() => vi.advanceTimersByTimeAsync(6_000));
    await waitFor(async () =>
      expect((await cell()).textContent).toBe(
        "JiraExample SharedWorkingSyncing"
      )
    );
    await act(() => vi.advanceTimersByTimeAsync(22_000));
    await waitFor(async () =>
      expect((await cell()).textContent).toBe("JiraExample SharedWorking")
    );
  });

  it("opens and closes a row by a click on its Status badge", async () => {
    const user = userEvent.setup();
    renderPage();
    const row = await rowOf(/Jira\s*Example Ops/);
    const badge = within(within(row).getAllByRole("cell")[2]!).getByText(
      "Paused"
    );

    await user.click(badge);
    expect(row).toHaveAttribute("aria-expanded", "true");
    await user.click(badge);
    expect(row).toHaveAttribute("aria-expanded", "false");
  });

  it("keeps the bundled connector right after its main connector", async () => {
    renderPage();
    await rowOf(/Zoom Joined Meetings/);

    const names = screen
      .getAllByRole("row")
      .slice(1)
      .map((row) => row.querySelector("td")?.textContent);
    expect(names.indexOf("Zoom Joined Meetings")).toBe(
      names.indexOf("Zoom") + 1
    );
  });

  it("keeps duration and records in the expanded history, not in the list", async () => {
    const user = userEvent.setup();
    renderPage();
    const row = await rowOf(/GitHub\s*Example Corp/);

    expect(
      screen.getAllByRole("columnheader").map((head) => head.textContent)
    ).toEqual([
      "Connector",
      "Name",
      "Status",
      "Last sync",
      "Next sync",
      "Actions",
    ]);
    await user.click(row);
    expect(
      await screen.findByRole("columnheader", { name: "Duration" })
    ).toBeInTheDocument();
  });

  it("shows a long name and a long failure in full only where there is room", async () => {
    const user = fakeTimers();
    renderPage();
    const long = "Example Corporation Engineering Platform Mirror Europe West";
    await addGitHub(user, long, "bad-token");
    await settleChecks();
    const row = /GitHub\s*Example Corporation/;
    await waitFor(async () =>
      expect(within(await rowOf(row)).getByText("Failing")).toBeInTheDocument()
    );

    expect(within(await rowOf(row)).getByText(long)).toHaveAttribute(
      "title",
      long
    );
    await user.click(await rowOf(row));
    const panel = document.getElementById(
      (await rowOf(row)).getAttribute("aria-controls")!
    )!;
    expect(
      within(panel).getByText("GitHub refused the credentials.")
    ).toBeVisible();
  });

  it("offers no change or removal of an operator connector and says why", async () => {
    const user = userEvent.setup();
    renderPage();

    expect(
      within(await rowOf(/^Zoom\s*Managed/)).getByText(
        "Managed by your operator"
      )
    ).toBeInTheDocument();
    const menu = await menuOf(user, /^Zoom\s*Managed/);
    expect(
      within(menu)
        .getAllByRole("menuitem")
        .map((i) => i.textContent)
    ).toEqual(["Pause schedule"]);
  });

  it("offers neither Pause nor Resume while the operator holds the pause", async () => {
    const user = userEvent.setup();
    renderPage();

    const menu = await menuOf(user, /Jira\s*Example Ops/);
    expect(
      within(menu)
        .getAllByRole("menuitem")
        .map((item) => item.textContent)
    ).toEqual(["Edit", "Remove"]);
  });

  it("pauses and resumes a connector from its row", async () => {
    const user = userEvent.setup();
    renderPage();

    await user.click(
      within(await menuOf(user, /GitHub\s*Example Corp/)).getByRole(
        "menuitem",
        {
          name: "Pause schedule",
        }
      )
    );
    const row = /GitHub\s*Example Corp/;
    await waitFor(async () =>
      expect(within(await rowOf(row)).getByText("Paused")).toBeInTheDocument()
    );
    await expectStatusCell(row, "Paused", "Paused by an admin.");
    expect(
      within(await menuOf(user, row)).getByRole("menuitem", {
        name: "Resume schedule",
      })
    ).toBeInTheDocument();
  });

  it("pauses from the row menu, and the row, the card and Sync now follow", async () => {
    const user = userEvent.setup();
    renderPage();
    const row = /GitHub\s*Example Corp/;
    await user.click(await rowOf(row));
    const pane = (await screen.findByText("Schedule")).closest(
      "[data-slot=connector-schedule-pane]"
    )!;

    await user.click(
      within(await menuOf(user, row)).getByRole("menuitem", {
        name: "Pause schedule",
      })
    );

    await waitFor(() => expect(pane).toHaveTextContent("Paused by an admin."));
    expect(
      within(pane as HTMLElement).getByRole("combobox", { name: "Runs" })
    ).toBeEnabled();
    expect(
      within(await rowOf(row)).queryByRole("button", { name: "Sync now" })
    ).not.toBeInTheDocument();
  });

  it("says Paused in one way in the row and the pane, with no next sync", async () => {
    const user = userEvent.setup();
    renderPage();
    const operator = /Jira\s*Example Ops/;
    const nextSync = async (name: RegExp) =>
      within(await rowOf(name)).getAllByRole("cell")[4];

    expect(await nextSync(operator)).toHaveTextContent(/^—$/);
    await user.click(await rowOf(operator));
    const pane = await screen.findByText("Schedule");
    const details = pane.closest("[data-slot=connector-schedule-pane]")!;
    await waitFor(() =>
      expect(
        within(details as HTMLElement).getByText(
          "Paused by your operator. Ask them to resume it."
        )
      ).toBeInTheDocument()
    );
    expect(
      within(details as HTMLElement).getByText("Paused")
    ).toBeInTheDocument();
    expect(details).not.toHaveTextContent(
      /Default|Suspended|suspended|Manual pause/
    );
    expect(details.querySelector("time")).toBeNull();
    expect(
      within(details as HTMLElement).getByRole("combobox", { name: "Runs" })
    ).toBeEnabled();

    const admin = /GitHub\s*Example Corp/;
    await user.click(await rowOf(operator));
    await user.click(await rowOf(admin));
    await user.click(
      within(await menuOf(user, admin)).getByRole("menuitem", {
        name: "Pause schedule",
      })
    );
    await waitFor(async () =>
      expect(await nextSync(admin)).toHaveTextContent(/^—$/)
    );
    expect(document.body).not.toHaveTextContent(/Suspended|Manual pause/);
  });

  it.each([
    [/GitHub\s*Example Corp/, "Failing", ["Failed"]],
    [/Jira\s*Example Ops/, "Paused", ["Failed"]],
    [/Jira\s*Example Shared/, "Working", []],
    [/^Zoom\s*Managed/, "Working", []],
    [/Zoom Joined Meetings/, "Working", ["Cancelled"]],
  ])(
    "marks the last sync of %s, whose status is %s, with %j",
    async (name, status, outcomes) => {
      renderPage();
      const cells = within(await rowOf(name)).getAllByRole("cell");

      expect(cells[2].textContent).toBe(status);
      expect(
        within(cells[3])
          .queryAllByRole("img")
          .map((icon) => icon.getAttribute("aria-label"))
      ).toEqual(outcomes);
    }
  );

  it("says Queued after Sync now, then Syncing until the sync ends, then how long ago it started", async () => {
    const user = fakeTimers();
    renderPage();
    const row = /Jira\s*Example Shared/;
    const lastSync = async () =>
      within(await rowOf(row)).getAllByRole("cell")[3];
    expect(await lastSync()).toHaveTextContent(/^\d+ (min|h) ago$/);

    await user.click(
      within(await rowOf(row)).getByRole("button", { name: "Sync now" })
    );
    await user.click(
      within(
        await screen.findByRole("dialog", { name: "Start sync now?" })
      ).getByRole("button", { name: "Sync now" })
    );
    await waitFor(async () =>
      expect((await lastSync()).textContent).toMatch(/^Queued \d+s$/)
    );
    for (const seconds of [6, 6]) {
      await act(() => vi.advanceTimersByTimeAsync(seconds * 1_000));
      await waitFor(async () =>
        expect((await lastSync()).textContent).toBe("Syncing")
      );
      expect(
        (await lastSync()).querySelector("[data-slot=running-sync-indicator]")
      ).toBeInTheDocument();
    }
    await act(() => vi.advanceTimersByTimeAsync(10_000));
    await waitFor(async () =>
      expect((await lastSync()).textContent).toBe("just now")
    );
  });

  it("turns a row that failed on its sync to Working once Sync now succeeds, with no reload", async () => {
    const user = fakeTimers();
    renderPage();
    const row = /GitHub\s*Example Corp/;
    expect(within(await rowOf(row)).getByText("Failing")).toBeInTheDocument();

    await user.click(
      within(await rowOf(row)).getByRole("button", { name: "Sync now" })
    );
    await user.click(
      within(
        await screen.findByRole("dialog", { name: "Start sync now?" })
      ).getByRole("button", { name: "Sync now" })
    );
    await act(() => vi.advanceTimersByTimeAsync(22_000));

    await waitFor(async () =>
      expect(within(await rowOf(row)).getByText("Working")).toBeInTheDocument()
    );
    expect(within(await rowOf(row)).getAllByRole("cell")[3]).toHaveTextContent(
      /^just now$/
    );
  });

  it("names the connector by its title and current name when it asks to sync", async () => {
    const user = fakeTimers();
    renderPage();
    const form = await openForm(
      user,
      /GitHub\s*Example Corp/,
      "GitHub · Example Corp"
    );
    const name = within(form).getByLabelText(/^Name/);
    await user.clear(name);
    await user.type(name, "Example Renamed");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await settleChecks();

    await user.click(
      await within(await rowOf(/GitHub\s*Example Renamed/)).findByRole(
        "button",
        { name: "Sync now" }
      )
    );
    const confirm = await screen.findByRole("dialog", {
      name: "Start sync now?",
    });
    expect(confirm).toHaveTextContent("GitHub · Example Renamed");
    expect(confirm).not.toHaveTextContent(/github-example-corp|Example Corp\b/);
  });

  it("shows the sentence of the service when it refuses a pause", async () => {
    const user = userEvent.setup();
    server.use(
      http.put(
        `${CONNECTORS_BASE}/connectors/:connector/:sourceId/schedule/suspension`,
        () =>
          HttpResponse.json(
            { status: 409, detail: "An upgrade holds this connector." },
            { status: 409 }
          )
      )
    );
    renderPage();

    await user.click(
      within(await menuOf(user, /GitHub\s*Example Corp/)).getByRole(
        "menuitem",
        { name: "Pause schedule" }
      )
    );

    await waitFor(() =>
      expect(toastsOf(toast, "error")).toEqual([
        expect.objectContaining({ title: "An upgrade holds this connector." }),
      ])
    );
  });

  it("shows the sentence of the service when it refuses a sync", async () => {
    const user = userEvent.setup();
    server.use(
      http.post(
        `${CONNECTORS_BASE}/connectors/:connector/:sourceId/syncs`,
        () =>
          HttpResponse.json(
            {
              status: 409,
              detail: "The schedule of this connector is paused.",
            },
            { status: 409 }
          )
      )
    );
    renderPage();

    await user.click(
      within(await rowOf(/GitHub\s*Example Corp/)).getByRole("button", {
        name: "Sync now",
      })
    );
    const confirm = await screen.findByRole("dialog", {
      name: "Start sync now?",
    });
    await user.click(within(confirm).getByRole("button", { name: "Sync now" }));

    expect(
      await within(confirm).findByText(
        "The schedule of this connector is paused."
      )
    ).toBeInTheDocument();
  });

  it("says how to start when there is no connector", async () => {
    server.use(
      http.get(`${CONNECTORS_BASE}/connectors`, () =>
        HttpResponse.json({ instances: [] })
      ),
      http.get(`${CONNECTORS_BASE}/connector-health`, () =>
        HttpResponse.json({
          as_of: new Date().toISOString(),
          history_available: true,
          sync_actions_available: true,
          connectors: [],
        })
      )
    );
    renderPage();

    expect(await screen.findByText("No connectors yet.")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Add connector" })
    ).toBeInTheDocument();
  });
});

describe("adding and changing a connector", () => {
  it("closes the form, says the check runs, shows Checking, and turns Working by itself", async () => {
    const user = fakeTimers();
    renderPage();

    await addGitHub(user, "Example Lab", "example-token");

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    expect(toastsOf(toast, "info")).toEqual([
      expect.objectContaining({
        title: "Saved. Checking the connection.",
      }),
    ]);
    expect(toastsOf(toast, "success")).toEqual([]);
    const created = await rowOf(/GitHub\s*Example Lab/);
    expect(within(created).getByText("Checking")).toBeInTheDocument();
    expect(
      within(created).queryByRole("button", { name: "Sync now" })
    ).toBeNull();
    expect(
      within(await menuOf(user, /GitHub\s*Example Lab/))
        .getAllByRole("menuitem")
        .map((item) => item.textContent)
    ).toEqual(["Edit", "Remove"]);
    await user.keyboard("{Escape}");

    await settleChecks();
    await waitFor(async () =>
      expect(
        within(await rowOf(/GitHub\s*Example Lab/)).getByText("Working")
      ).toBeInTheDocument()
    );
  });

  it("shows a new bundled connector with its main one, and starts the first sync of both when the check passes", async () => {
    const user = fakeTimers();
    renderPage();
    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    const picker = await screen.findByRole("dialog", { name: "Add connector" });
    await user.click(within(picker).getByRole("button", { name: /^Zoom$/ }));
    const form = await screen.findByRole("dialog", { name: "Add Zoom" });
    await user.type(within(form).getByLabelText(/^Name/), "Example Meet");
    await user.type(within(form).getByLabelText(/Account ID/), "example");
    await user.type(within(form).getByLabelText(/Client ID/), "example");
    await user.type(within(form).getByLabelText(/Client secret/), "example");
    await user.click(within(form).getByRole("button", { name: "Save" }));

    const bundled = /Zoom Joined Meetings\s*Example Meet/;
    expect(
      within(await rowOf(bundled)).getByText("Checking")
    ).toBeInTheDocument();
    await settleChecks();
    await waitFor(async () =>
      expect(
        within(await rowOf(bundled)).getByText("Working")
      ).toBeInTheDocument()
    );

    const rows = screen.getAllByRole("row");
    const main = rows.indexOf(await rowOf(/^Zoom\s*Example Meet/));
    expect(rows[main + 1]).toBe(await rowOf(bundled));
    for (const row of [rows[main], rows[main + 1]])
      expect(within(row).getAllByRole("cell")[3]).toHaveTextContent(
        /^(Queued|Syncing)/
      );

    await act(() => vi.advanceTimersByTimeAsync(22_000));
    for (const row of [/^Zoom\s*Example Meet/, bundled])
      await waitFor(async () =>
        expect(
          within(await rowOf(row)).getAllByRole("cell")[3]
        ).toHaveTextContent(/^just now$/)
      );
  });

  it("shows the reason of a refused token and lets the admin fix it", async () => {
    const user = fakeTimers();
    renderPage();
    await addGitHub(user, "Example Lab", "bad-token");
    await settleChecks();
    const row = /GitHub\s*Example Lab/;
    const reason = "GitHub refused the credentials.";
    await waitFor(async () =>
      expect(within(await rowOf(row)).getByText("Failing")).toBeInTheDocument()
    );
    await expectStatusCell(row, "Failing", reason);
    expect(within(await rowOf(row)).queryByText(reason)).toBeNull();

    await user.click(await rowOf(row));
    const panel = document.getElementById(
      (await rowOf(row)).getAttribute("aria-controls")!
    )!;
    expect(within(panel).getByRole("alert")).toHaveTextContent(reason);

    const form = await openForm(user, row, "GitHub · Example Lab");
    expect(within(form).getByText(reason)).toBeVisible();
    expect(within(form).queryByText("Failing")).toBeNull();
    await user.type(within(form).getByLabelText(/Access token/), "good-token");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await settleChecks();

    await waitFor(async () =>
      expect(within(await rowOf(row)).getByText("Working")).toBeInTheDocument()
    );
  });

  async function saveRefusedToken(user: UserEvent, row: RegExp) {
    const form = await openForm(user, row, "GitHub · Example Corp");
    await user.type(within(form).getByLabelText(/Access token/), "bad-token");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await settleChecks();
    await waitFor(async () =>
      expect(within(await rowOf(row)).getByText("Failing")).toBeInTheDocument()
    );
  }

  async function expectPaneFailing(user: UserEvent, row: RegExp) {
    await user.click(await rowOf(row));
    const pane = await waitFor(() => {
      const status = document.querySelector<HTMLElement>(
        "[data-slot=schedule-header-status]"
      );
      expect(status).toHaveTextContent(/^Failing$/);
      return status!.closest<HTMLElement>(
        "[data-slot=connector-schedule-pane]"
      )!;
    });
    const trigger = within(pane)
      .getByText("Failing")
      .closest<HTMLElement>("[tabindex]")!;
    await act(async () => {
      trigger.focus();
    });
    expect(await screen.findByRole("tooltip")).toHaveTextContent(
      "GitHub refused the credentials."
    );
    expect(pane).not.toHaveTextContent(/Paused|waiting/i);
    return pane;
  }

  it("shows a failed change as Failing in the row and the pane, and offers Pause", async () => {
    const user = fakeTimers();
    renderPage();
    const row = /GitHub\s*Example Corp/;
    await saveRefusedToken(user, row);

    await waitFor(async () =>
      expect(
        within(await rowOf(row)).getAllByRole("cell")[4]
      ).toHaveTextContent(/^—$/)
    );
    expect(await rowOf(row)).not.toHaveTextContent("Paused");
    expect((await rowOf(row)).querySelector('[title="Paused"]')).toBeNull();
    expect(
      within(await menuOf(user, row))
        .getAllByRole("menuitem")
        .map((item) => item.textContent)
    ).toEqual(["Edit", "Pause schedule", "Remove"]);
    await user.keyboard("{Escape}");

    await expectPaneFailing(user, row);
  });

  it("shows an admin pause whose new settings fail as Failing with the reason, and offers Resume", async () => {
    const user = fakeTimers();
    renderPage();
    const row = /GitHub\s*Example Corp/;
    await user.click(
      within(await menuOf(user, row)).getByRole("menuitem", {
        name: "Pause schedule",
      })
    );
    await waitFor(async () =>
      expect(within(await rowOf(row)).getByText("Paused")).toBeInTheDocument()
    );

    await saveRefusedToken(user, row);

    expect((await rowOf(row)).querySelector('[title="Paused"]')).toBeNull();
    expect(
      within(await menuOf(user, row))
        .getAllByRole("menuitem")
        .map((item) => item.textContent)
    ).toEqual(["Edit", "Resume schedule", "Remove"]);
    await user.keyboard("{Escape}");
    await expectPaneFailing(user, row);
  });

  it("offers Edit in the banner of a connector that fails because of its settings, and only the reason after a failed sync", async () => {
    const user = fakeTimers();
    renderPage();
    await addGitHub(user, "Example Lab", "bad-token");
    await settleChecks();
    const row = /GitHub\s*Example Lab/;
    await waitFor(async () =>
      expect(within(await rowOf(row)).getByText("Failing")).toBeInTheDocument()
    );

    expect(
      within(await rowOf(row)).queryByRole("button", { name: "Sync now" })
    ).not.toBeInTheDocument();
    await user.click(await rowOf(/GitHub\s*Example Corp/));
    const failedSync = await screen.findByRole("alert");
    expect(failedSync).toHaveTextContent(SYNC_FAILURE);
    expect(within(failedSync).queryByRole("button")).toBeNull();
    expect(screen.queryByRole("button", { name: "Edit" })).toBeNull();
    await expectStatusCell(/GitHub\s*Example Corp/, "Failing", SYNC_FAILURE);

    await user.click(await rowOf(row));
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    expect(
      await screen.findByRole("dialog", { name: "Edit GitHub · Example Lab" })
    ).toBeInTheDocument();
  });

  describe("for an admin who is not an owner", () => {
    const menuItems = (menu: HTMLElement) =>
      within(menu)
        .getAllByRole("menuitem")
        .map((item) => item.textContent);

    it("shows the list, the status, the syncs and the schedule, and offers no Add, Edit or Remove", async () => {
      caller.isOwner = false;
      const user = userEvent.setup();
      renderPage();
      const row = /Jira\s*Example Shared/;

      expect(within(await rowOf(row)).getByText("Working")).toBeInTheDocument();
      expect(
        within(await rowOf(row)).getByRole("button", { name: "Sync now" })
      ).toBeEnabled();
      const menu = await menuOf(user, row);
      expect(menuItems(menu)).toEqual(["Pause schedule"]);
      await user.click(
        within(menu).getByRole("menuitem", { name: "Pause schedule" })
      );
      await within(await rowOf(row)).findByText("Paused");
      expect(menuItems(await menuOf(user, row))).toEqual(["Resume schedule"]);
      await user.keyboard("{Escape}");

      await user.click(await rowOf(row));
      expect(
        await screen.findByRole("combobox", { name: "Runs" })
      ).toBeEnabled();
      expect(
        screen.queryByRole("button", { name: "Add connector" })
      ).not.toBeInTheDocument();
      expect(
        screen.queryByRole("button", { name: "Edit" })
      ).not.toBeInTheDocument();
    });

    it("offers no Edit in the banner of a connector that fails because of its settings", async () => {
      const user = fakeTimers();
      await createConnectorInstance({
        connector: "jira",
        display_name: "Example Lab",
        fields: {
          jira_instance_url: "https://tracker.example.com",
          jira_email: "admin@example.com",
          jira_api_token: "bad-token",
        },
      });
      caller.isOwner = false;
      renderPage();
      const row = /Jira\s*Example Lab/;
      await settleChecks();
      await waitFor(async () =>
        expect(
          within(await rowOf(row)).getByText("Failing")
        ).toBeInTheDocument()
      );

      await user.click(await rowOf(row));
      const banner = await screen.findByRole("alert");
      expect(banner).toHaveTextContent(/refused/);
      expect(within(banner).queryByRole("button")).toBeNull();
    });

    it("offers no Add in an empty list, and says nothing about a catalog that did not load", async () => {
      caller.isOwner = false;
      server.use(
        http.get(`${CONNECTORS_BASE}/connectors`, () =>
          HttpResponse.json({ instances: [] })
        ),
        http.get(`${CONNECTORS_BASE}/connector-health`, () =>
          HttpResponse.json({
            as_of: "2026-01-15T10:00:00Z",
            connectors: [],
          })
        ),
        http.get(
          `${CONNECTORS_BASE}/connector-catalog`,
          () => new HttpResponse(null, { status: 503 })
        )
      );
      renderPage();

      expect(await screen.findByText("No connectors yet.")).toBeInTheDocument();
      expect(
        screen.queryByRole("button", { name: "Add connector" })
      ).not.toBeInTheDocument();
      expect(
        screen.queryByText("Could not load the connectors you can add.")
      ).not.toBeInTheDocument();
    });
  });

  it("shows the general failure when the service refuses a save or a removal of a caller who is no longer an owner", async () => {
    const user = userEvent.setup();
    renderPage();
    const row = /Jira\s*Example Shared/;
    const refused = () => new HttpResponse(null, { status: 403 });
    server.use(
      http.patch(`${CONNECTORS_BASE}/connectors/:connector/:id`, refused),
      http.delete(`${CONNECTORS_BASE}/connectors/:connector/:id`, refused)
    );

    const form = await openForm(user, row, "Jira · Example Shared");
    await user.type(within(form).getByLabelText(/^Name/), " 2");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(
      await within(form).findByText("Could not save. Try again.")
    ).toBeInTheDocument();
    await user.click(within(form).getByRole("button", { name: "Cancel" }));
    await discard(user);

    await user.click(
      within(await menuOf(user, row)).getByRole("menuitem", { name: "Remove" })
    );
    const ask = await screen.findByRole("dialog", { name: /^Remove / });
    await user.click(within(ask).getByRole("button", { name: "Remove" }));
    expect(
      await within(ask).findByText("Could not remove. Try again.")
    ).toBeInTheDocument();
  });

  it("keeps Cancel sync on a failing row while its sync runs", async () => {
    const user = fakeTimers();
    renderPage();
    await addGitHub(user, "Example Lab", "good-token");
    await settleChecks();
    const row = /GitHub\s*Example Lab/;
    await within(await rowOf(row)).findByRole("button", {
      name: "Cancel sync",
    });
    const form = await openForm(user, row, "GitHub · Example Lab");
    await user.type(within(form).getByLabelText(/Access token/), "bad-token");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await settleChecks();

    await waitFor(async () =>
      expect(within(await rowOf(row)).getByText("Failing")).toBeInTheDocument()
    );
    expect(
      within(await rowOf(row)).getByRole("button", { name: "Cancel sync" })
    ).toBeInTheDocument();
  });

  it("says nothing about a failed sync or the status in the edit form", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await openForm(
      user,
      /GitHub\s*Example Corp/,
      "GitHub · Example Corp"
    );

    expect(within(form).queryByText(/Failing|last sync/)).toBeNull();
  });

  it("asks for the saved token again when the address changes, and says why", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await openForm(
      user,
      /Jira\s*Example Ops/,
      "Jira · Example Ops"
    );
    expect(within(form).getByLabelText(/API token/)).toHaveAttribute(
      "placeholder"
    );

    const url = within(form).getByLabelText(/Jira Cloud URL/);
    await user.clear(url);
    await user.type(url, "https://new.example.com");
    const token = within(form).getByLabelText(/API token/);
    expect(token).not.toHaveAttribute("placeholder");
    expect(token).toBeRequired();
    expect(token).toHaveValue("");
    expect(token).toHaveAccessibleDescription(
      expect.stringContaining("Enter it again. The address or account changed.")
    );
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(token).toHaveAttribute("aria-invalid", "true");
    expect(within(form).getAllByText(/^Enter it again/)).toHaveLength(1);

    await user.type(token, "example-token");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
  });

  it("keeps the token the admin typed after an address change", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await openForm(
      user,
      /Jira\s*Example Ops/,
      "Jira · Example Ops"
    );
    const url = within(form).getByLabelText(/Jira Cloud URL/);
    await user.clear(url);
    await user.type(url, "https://new.example.com");
    await user.type(within(form).getByLabelText(/API token/), "new-token");

    expect(within(form).getByLabelText(/API token/)).toHaveValue("new-token");
  });

  it("says the date format when the admin leaves a date that does not parse, and not while they type", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await FORMS.add(user);
    const date = within(form).getByRole("textbox", { name: /Start date/ });

    await user.type(date, "2026-02-31");
    expect(date).not.toHaveAttribute("aria-invalid");
    await user.tab();
    expect(date).toHaveAccessibleDescription(/Use the format YYYY-MM-DD\./);
    expect(date).toHaveAttribute("aria-invalid", "true");

    await user.type(date, "{Backspace}");
    expect(date).not.toHaveAttribute("aria-invalid");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(date).toHaveAccessibleDescription(/Use the format YYYY-MM-DD\./);
  });

  it("returns the focus to Add connector when the picker or the add form closes", async () => {
    const user = userEvent.setup();
    renderPage();
    const add = await screen.findByRole("button", { name: "Add connector" });
    await openPicker(user);
    await user.keyboard("{Escape}");
    await waitFor(() => expect(add).toHaveFocus());

    await FORMS.add(user);
    await user.keyboard("{Escape}");
    await waitFor(() => expect(add).toHaveFocus());
  });

  it("moves the focus to the new row after Save, and to the next row after Remove", async () => {
    const user = userEvent.setup();
    renderPage();
    await addGitHub(user, "Example Lab", "example-token");
    await waitFor(async () =>
      expect(await rowOf(/GitHub\s*Example Lab/)).toHaveFocus()
    );

    await removeRow(user, /GitHub\s*Example Corp/);
    await waitFor(async () =>
      expect(await rowOf(/GitHub\s*Example Lab/)).toHaveFocus()
    );
  });

  it("moves the focus to Add connector after the last row is removed", async () => {
    const user = userEvent.setup();
    let removed = false;
    server.use(
      http.get(`${CONNECTORS_BASE}/connector-health`, () =>
        HttpResponse.json({
          as_of: new Date().toISOString(),
          history_available: true,
          sync_actions_available: true,
          connectors: [],
        })
      ),
      http.get(`${CONNECTORS_BASE}/connectors`, () =>
        HttpResponse.json({ instances: removed ? [] : [ONLY_INSTANCE] })
      ),
      http.delete(`${CONNECTORS_BASE}/connectors/:connector/:sourceId`, () => {
        removed = true;
        return new HttpResponse(null, { status: 204 });
      })
    );
    renderPage();
    await removeRow(user, /GitHub\s*Example Corp/);

    expect(await screen.findByText("No connectors yet.")).toBeInTheDocument();
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Add connector" })
      ).toHaveFocus()
    );
  });

  async function removeRow(user: UserEvent, row: RegExp) {
    await user.click(
      within(await menuOf(user, row)).getByRole("menuitem", { name: "Remove" })
    );
    await user.click(
      within(await screen.findByRole("dialog", { name: /^Remove / })).getByRole(
        "button",
        { name: "Remove" }
      )
    );
  }

  it("reads the error of a field as the description of its input", async () => {
    const user = userEvent.setup();
    renderPage();
    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    const picker = await screen.findByRole("dialog", { name: "Add connector" });
    await user.click(within(picker).getByRole("button", { name: /^GitHub$/ }));
    const form = await screen.findByRole("dialog", { name: "Add GitHub" });
    await user.click(within(form).getByRole("button", { name: "Save" }));

    const name = within(form).getByLabelText(/^Name/);
    await waitFor(() => expect(name).toHaveAttribute("aria-invalid", "true"));
    expect(name).toHaveAccessibleDescription(/^Enter/);
    expect(
      within(form).getByLabelText(/Access token/)
    ).toHaveAccessibleDescription(/Enter/);
  });

  it("says that a removal failed, not a save", async () => {
    const user = userEvent.setup();
    renderPage();
    server.use(
      http.delete(
        `${CONNECTORS_BASE}/connectors/:connector/:sourceId`,
        () => new HttpResponse(null, { status: 500 })
      )
    );
    await user.click(
      within(await menuOf(user, /GitHub\s*Example Corp/)).getByRole(
        "menuitem",
        { name: "Remove" }
      )
    );
    const confirm = await screen.findByRole("dialog", {
      name: "Remove GitHub · Example Corp?",
    });
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));

    expect(
      await within(confirm).findByText("Could not remove. Try again.")
    ).toBeInTheDocument();
  });

  it("names the bundled connectors that leave with a removed connector", async () => {
    const user = fakeTimers();
    renderPage();
    await addZoom(user, "Example Meetings");
    await settleChecks();

    await user.click(
      within(await menuOf(user, /^Zoom\s*Example Meetings/)).getByRole(
        "menuitem",
        { name: "Remove" }
      )
    );

    expect(
      await screen.findByRole("dialog", {
        name: "Remove Zoom · Example Meetings?",
      })
    ).toHaveAccessibleDescription(
      "This also removes Zoom Joined Meetings. Their syncs stop, and their data no longer shows in analytics."
    );
  });

  it("says that each empty required field needs a value", async () => {
    const user = userEvent.setup();
    renderPage();
    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    const picker = await screen.findByRole("dialog", { name: "Add connector" });
    await user.click(within(picker).getByRole("button", { name: /^GitHub$/ }));
    const form = await screen.findByRole("dialog", { name: "Add GitHub" });
    await user.click(within(form).getByRole("button", { name: "Save" }));

    for (const control of [
      within(form).getByLabelText(/^Name/),
      within(form).getByLabelText(/Access token/),
      within(form).getByRole("textbox", { name: /Start date/ }),
    ])
      await waitFor(() =>
        expect(control).toHaveAccessibleDescription(
          expect.stringContaining("Enter a value.")
        )
      );
  });

  it("brings a refused field into view with its message", async () => {
    const shown = vi.fn();
    Element.prototype.scrollIntoView = function () {
      shown(this.textContent);
    };
    try {
      const user = userEvent.setup();
      renderPage();
      await user.click(
        await screen.findByRole("button", { name: "Add connector" })
      );
      await user.click(await screen.findByRole("button", { name: /^GitHub$/ }));
      const form = await screen.findByRole("dialog", { name: "Add GitHub" });
      await user.type(within(form).getByLabelText(/^Name/), "Example Lab");
      await user.type(within(form).getByLabelText(/Access token/), "x");
      await user.type(
        within(form).getByRole("combobox", { name: /Organizations/ }),
        "example-org{Enter}"
      );
      shown.mockClear();
      await user.click(within(form).getByRole("button", { name: "Save" }));

      await waitFor(() =>
        expect(shown).toHaveBeenCalledWith(
          expect.stringMatching(/^Start date.*Enter a value\.$/)
        )
      );
    } finally {
      Reflect.deleteProperty(Element.prototype, "scrollIntoView");
    }
  });

  it("clears the error of a field when the admin changes that field", async () => {
    const user = userEvent.setup();
    renderPage();
    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    const picker = await screen.findByRole("dialog", { name: "Add connector" });
    await user.click(within(picker).getByRole("button", { name: /^GitHub$/ }));
    const form = await screen.findByRole("dialog", { name: "Add GitHub" });
    await user.click(within(form).getByRole("button", { name: "Save" }));
    const name = within(form).getByLabelText(/^Name/);
    const token = within(form).getByLabelText(/Access token/);
    await waitFor(() => expect(name).toHaveAttribute("aria-invalid", "true"));

    await user.type(name, "Example Lab");
    await user.type(token, "x");

    expect(name).not.toHaveAttribute("aria-invalid");
    expect(name).not.toHaveAccessibleDescription(/Enter/);
    expect(token).not.toHaveAttribute("aria-invalid");
    expect(
      within(form).getByRole("combobox", { name: /Organizations/ })
    ).toHaveAttribute("aria-invalid", "true");
  });

  it("saves an organization that is still in the list box, also when Save takes no focus", async () => {
    const user = userEvent.setup();
    renderPage();
    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    const picker = await screen.findByRole("dialog", { name: "Add connector" });
    await user.click(within(picker).getByRole("button", { name: /^GitHub$/ }));
    const form = await screen.findByRole("dialog", { name: "Add GitHub" });
    await user.type(within(form).getByLabelText(/^Name/), "Example Lab");
    await user.type(within(form).getByLabelText(/Access token/), "x");
    await user.type(
      within(form).getByRole("textbox", { name: /Start date/ }),
      "2026-01-01"
    );
    await user.type(
      within(form).getByRole("combobox", { name: /Organizations/ }),
      "example-lab"
    );
    const save = within(form).getByRole<HTMLButtonElement>("button", {
      name: "Save",
    });
    act(() => save.click());

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    const saved = await openForm(
      user,
      /GitHub\s*Example Lab/,
      "GitHub · Example Lab"
    );
    expect(
      within(saved).getByRole("button", { name: "Remove example-lab" })
    ).toBeInTheDocument();
  });

  it("adds no list item while Save is pressed, so the button stays under the pointer", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await FORMS.add(user);
    const orgs = within(form).getByRole("combobox", { name: /Organizations/ });
    await user.type(orgs, "example-lab");

    await user.pointer({
      keys: "[MouseLeft>]",
      target: within(form).getByRole("button", { name: "Save" }),
    });

    expect(orgs).toHaveFocus();
    expect(orgs).toHaveValue("example-lab");
  });

  it("moves to the first field to fix when Save is refused", async () => {
    const user = userEvent.setup();
    renderPage();
    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    const picker = await screen.findByRole("dialog", { name: "Add connector" });
    await user.click(within(picker).getByRole("button", { name: /^GitHub$/ }));
    const form = await screen.findByRole("dialog", { name: "Add GitHub" });
    await user.type(within(form).getByLabelText(/^Name/), "Example Lab");
    await user.type(within(form).getByLabelText(/Access token/), "x");
    await user.type(
      within(form).getByRole("combobox", { name: /Organizations/ }),
      "example-lab{Enter}"
    );
    await user.type(
      within(form).getByRole("textbox", { name: /Start date/ }),
      "2026-01-01"
    );
    await user.clear(within(form).getByLabelText(/^Name/));
    await user.type(within(form).getByLabelText(/^Name/), "Example Corp");
    await user.click(within(form).getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(within(form).getByLabelText(/^Name/)).toHaveFocus()
    );
  });

  const FORMS = {
    add: async (user: UserEvent) => {
      await user.click(
        await screen.findByRole("button", { name: "Add connector" })
      );
      const picker = await screen.findByRole("dialog", {
        name: "Add connector",
      });
      await user.click(
        within(picker).getByRole("button", { name: /^GitHub$/ })
      );
      return screen.findByRole("dialog", { name: "Add GitHub" });
    },
    edit: (user: UserEvent) =>
      openForm(user, /GitHub\s*Example Corp/, "GitHub · Example Corp"),
  };
  const LEAVE = {
    Escape: (user: UserEvent) => user.keyboard("{Escape}"),
    "the X": (user: UserEvent, form: HTMLElement) =>
      user.click(within(form).getByRole("button", { name: "Close" })),
    Cancel: (user: UserEvent, form: HTMLElement) =>
      user.click(within(form).getByRole("button", { name: "Cancel" })),
    "a click outside": () => pressOutside(),
  };
  type Leave = keyof typeof LEAVE;

  async function pressOutside() {
    const backdrop = document.querySelector('[role="presentation"]')!;
    await act(async () => {
      fireEvent.pointerDown(backdrop);
      fireEvent.mouseDown(backdrop);
      fireEvent.click(backdrop);
    });
  }

  it.each(
    (["add", "edit"] as const).flatMap((kind) =>
      (["Escape", "the X", "Cancel"] as const).map((leave) => ({ kind, leave }))
    )
  )(
    "asks once before $leave drops input on the $kind form",
    async ({ kind, leave }) => {
      const user = userEvent.setup();
      renderPage();
      const form = await FORMS[kind](user);
      const orgs = within(form).getByRole("combobox", {
        name: /Organizations/,
      });
      await user.type(orgs, "example-two{Enter}");

      await LEAVE[leave](user, form);
      const confirm = await screen.findByRole("dialog", {
        name: "Discard your changes?",
      });
      await user.click(
        within(confirm).getByRole("button", { name: "Keep editing" })
      );
      await waitFor(() => expect(confirm).not.toBeInTheDocument());
      expect(
        within(form).getByRole("button", { name: "Remove example-two" })
      ).toBeInTheDocument();

      await LEAVE[leave](user, form);
      await discard(user);
    }
  );

  it.each(["add", "edit"] as const)(
    "keeps a changed %s form open on a click outside, and asks nothing",
    async (kind) => {
      const user = userEvent.setup();
      renderPage();
      const form = await FORMS[kind](user);
      await user.type(within(form).getByLabelText(/^Name/), "x");

      await pressOutside();

      expect(form).toBeInTheDocument();
      expect(screen.getAllByRole("dialog")).toEqual([form]);
    }
  );

  it.each(
    (["add", "edit"] as const).flatMap((kind) =>
      (Object.keys(LEAVE) as Leave[]).map((leave) => ({ kind, leave }))
    )
  )(
    "closes an unchanged $kind form at once on $leave",
    async ({ kind, leave }) => {
      const user = userEvent.setup();
      renderPage();
      const form = await FORMS[kind](user);
      const name = within(form).getByLabelText(/^Name/);
      await user.type(name, "x");
      await user.type(name, "{Backspace}");

      await LEAVE[leave](user, form);

      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    }
  );

  async function openPicker(user: UserEvent) {
    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    const picker = await screen.findByRole("dialog", { name: "Add connector" });
    const search = within(picker).getByRole("searchbox", {
      name: "Search connectors",
    });
    const groups = () =>
      within(picker)
        .queryAllByRole("list")
        .map((group) => [
          document.getElementById(group.getAttribute("aria-labelledby")!)!
            .textContent,
          within(group)
            .getAllByRole("button")
            .map((item) => item.textContent),
        ]);
    return { picker, search, groups };
  }

  it.each([
    [
      "title, in any case and with spaces around it",
      " JIRA ",
      [["Task tracking", ["Jira"]]],
    ],
    ["neither title nor group, and then says so", "tube", []],
    [
      "group name, with every connector of the group",
      "people dir",
      [
        [
          "People directory",
          ["Active Directory", "BambooHR", "Microsoft Entra ID"],
        ],
      ],
    ],
    [
      "title in more than one group",
      "team",
      [["AI tools", ["ChatGPT Team", "Claude Team", "Claude Team Invoices"]]],
    ],
  ])("finds a connector by %s", async (_rule, query, expected) => {
    const user = userEvent.setup();
    renderPage();
    const { picker, search, groups } = await openPicker(user);
    await waitFor(() => expect(search).toHaveFocus());

    await user.keyboard(query);

    expect(groups()).toEqual(expected);
    expect(within(picker).queryByText("No connectors match.") !== null).toBe(
      expected.length === 0
    );
  });

  it("opens the form of a match with Tab and Enter from the search box", async () => {
    const user = userEvent.setup();
    renderPage();
    const { search } = await openPicker(user);
    await waitFor(() => expect(search).toHaveFocus());

    await user.keyboard("jira{Tab}{Enter}");

    expect(
      await screen.findByRole("dialog", { name: "Add Jira" })
    ).toBeInTheDocument();
  });

  it("puts what only an operator can add after the rest of its group, says it once, and keeps it in reach of the keyboard", async () => {
    const user = userEvent.setup();
    renderPage();
    const { picker, search, groups } = await openPicker(user);
    await user.type(search, "git");

    expect(groups()).toEqual([
      [
        "Git",
        [
          "Bitbucket Cloud",
          "GitHub",
          "GitHub DirectoryAsk your operator to add it",
          "GitLabAsk your operator to add it",
        ],
      ],
    ]);

    await user.clear(search);
    await user.type(search, "gitlab{Tab}");
    const operatorOnly = within(picker).getByRole("button", { name: /GitLab/ });
    expect(operatorOnly).toHaveFocus();
    expect(operatorOnly).toHaveAttribute("aria-disabled", "true");
    expect(operatorOnly).toHaveAccessibleName(/Ask your operator to add it/);

    await user.keyboard("{Enter}");
    await user.click(operatorOnly);
    expect(picker).toBeVisible();
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
  });

  it("keeps optional fields in a closed Advanced section that opens for an error", async () => {
    const user = userEvent.setup();
    renderPage();
    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", {
        name: /Active Directory/,
      })
    );
    const form = await screen.findByRole("dialog", {
      name: "Add Active Directory",
    });
    const advanced = within(form).getByRole("button", {
      name: "Advanced settings",
    });
    expect(advanced).toHaveAttribute("aria-expanded", "false");
    expect(within(form).queryByLabelText(/^Port/)).not.toBeInTheDocument();

    await user.click(advanced);
    expect(
      within(form).getByRole("checkbox", { name: /Use TLS/ })
    ).toBeChecked();
    await user.clear(
      within(form).getByRole("spinbutton", { name: /Page size/ })
    );
    await user.type(
      within(form).getByRole("spinbutton", { name: /Page size/ }),
      "0"
    );
    await user.click(advanced);
    await user.click(within(form).getByRole("button", { name: "Save" }));

    expect(advanced).toHaveAttribute("aria-expanded", "true");
    expect(
      within(form).getByText("Enter a number of 1 or more.")
    ).toBeInTheDocument();
  });

  it("adds a connector with a name and no id, and never shows the id that the service gives", async () => {
    const user = userEvent.setup();
    let sent: unknown;
    server.use(
      http.post(`${CONNECTORS_BASE}/connectors`, async ({ request }) => {
        sent = await request.clone().json();
      })
    );
    renderPage();

    await addGitHub(user, "Example Lab", "example-token");
    const row = await rowOf(/GitHub\s*Example Lab/);
    await waitFor(() => expect(row).toHaveFocus());

    expect(Object.keys(sent as object).toSorted()).toEqual([
      "connector",
      "display_name",
      "fields",
    ]);
    expect(row.id).toMatch(/github-[0-9a-f]{12}$/);
    await user.click(row);
    expect(document.body).not.toHaveTextContent(/github-[0-9a-f]{12}/);
  });

  it("keeps the edit form open when a new name is in use", async () => {
    const user = userEvent.setup();
    renderPage();
    await addGitHub(user, "Example Lab", "example-token");
    const form = await openForm(
      user,
      /GitHub\s*Example Lab/,
      "GitHub · Example Lab"
    );
    const name = within(form).getByLabelText(/^Name/);

    await user.clear(name);
    await user.type(name, "example corp");
    await user.click(within(form).getByRole("button", { name: "Save" }));

    expect(
      await within(form).findByText("Another GitHub connector uses this name.")
    ).toBeInTheDocument();
    expect(name).toBeInvalid();
    expect(name).toHaveValue("example corp");
  });

  it("names the conflict in its place", async () => {
    const user = userEvent.setup();
    renderPage();

    const taken = await addGitHub(user, "Example Corp", "example-token");
    expect(
      await within(taken).findByText("Another GitHub connector uses this name.")
    ).toBeInTheDocument();
    const takenName = within(taken).getByLabelText(/^Name/);
    expect(takenName).toBeInvalid();
    expect(takenName).toHaveValue("Example Corp");
    expect(within(taken).getByLabelText(/Access token/)).toHaveValue(
      "example-token"
    );
    await user.click(within(taken).getByRole("button", { name: "Cancel" }));
    await discard(user);

    const full = await addGitHub(user, "Over limit", "example-token");
    expect(
      await within(full).findByText(
        "You can have 20 connectors at most. Remove one to add another."
      )
    ).toBeInTheDocument();
  });

  it("reloads a connector someone else changed, keeps what the admin typed, and saves on the next try", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await openForm(
      user,
      /Jira\s*Example Shared/,
      "Jira · Example Shared"
    );
    const name = within(form).getByLabelText(/^Name/);
    await user.clear(name);
    await user.type(name, "Example Renamed");
    await user.click(
      within(form).getByRole("button", { name: "Advanced settings" })
    );
    const points = within(form).getByLabelText(/Story points field ID/);
    await user.type(points, "customfield_1");
    await user.click(within(form).getByRole("button", { name: "Save" }));

    const notice = await within(form).findByText(
      "Someone else changed this connector. Check the marked values and save again."
    );
    expect(notice.compareDocumentPosition(name)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING
    );
    expect(name).toHaveValue("Example Renamed");
    expect(points).toHaveValue("customfield_1");
    expect(within(form).getByLabelText(/Email/)).toHaveValue(
      "other-admin@example.com"
    );
    expect(within(form).getByLabelText(/Email/)).toHaveAccessibleDescription(
      expect.stringContaining("Changed by someone else")
    );
    expect(
      within(form).getByLabelText(/Jira Cloud URL/)
    ).not.toHaveAccessibleDescription(
      expect.stringContaining("Changed by someone else")
    );
    expect(name).not.toHaveAccessibleDescription(
      expect.stringContaining("Changed by someone else")
    );

    await user.type(within(form).getByLabelText(/API token/), "example-token");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(await rowOf(/Jira\s*Example Renamed/)).toBeInTheDocument();
  });

  const DIRECTORY = {
    ad_server_host: "dc.example.com",
    ad_search_base: "dc=example,dc=com",
    ad_bind_dn: "cn=reader,dc=example,dc=com",
    ad_bind_password: "example-password",
  };
  const TRACKER = {
    jira_instance_url: "https://tracker.example.com",
    jira_email: "admin@example.com",
    jira_api_token: "example-token",
  };

  it.each<{
    change: string;
    connector: string;
    title: string;
    fields: Record<string, JsonValue>;
    theirs: Record<string, JsonValue>;
    marked: { role: string; name: RegExp };
    secret: RegExp;
  }>([
    {
      change: "TLS off, where no value meant on",
      connector: "active-directory",
      title: "Active Directory",
      fields: DIRECTORY,
      theirs: { ad_use_ssl: false, ad_bind_password: "their-password" },
      marked: { role: "checkbox", name: /Use TLS/ },
      secret: /password/i,
    },
    {
      change: "a new address",
      connector: "jira",
      title: "Jira",
      fields: TRACKER,
      theirs: {
        jira_instance_url: "https://other.example.com",
        jira_api_token: "their-token",
      },
      marked: { role: "textbox", name: /Jira Cloud URL/ },
      secret: /API token/,
    },
  ])(
    "asks again for a typed secret when someone else saved $change",
    async ({ connector, title, fields, theirs, marked, secret }) => {
      const user = userEvent.setup();
      const created = await createConnectorInstance({
        connector,
        display_name: "Example Contested",
        fields,
      });
      const sent: unknown[] = [];
      server.use(
        http.patch(
          `${CONNECTORS_BASE}/connectors/:connector/:sourceId`,
          async ({ request }) => {
            sent.push(await request.clone().json());
          }
        )
      );
      renderPage();
      const form = await openForm(
        user,
        /Example Contested/,
        `${title} · Example Contested`
      );
      await user.type(within(form).getByLabelText(secret), "typed-before");
      await patchConnectorInstance(created, { fields: theirs });
      await user.click(within(form).getByRole("button", { name: "Save" }));

      await within(form).findByText(/Someone else changed this connector/);
      expect(
        within(form).getByRole(marked.role, { name: marked.name })
      ).toHaveAccessibleDescription(
        expect.stringContaining("Changed by someone else")
      );
      const input = within(form).getByLabelText(secret);
      expect(input).toHaveValue("");
      expect(input).toBeRequired();
      const before = sent.length;
      await user.click(within(form).getByRole("button", { name: "Save" }));
      expect(input).toBeInvalid();
      expect(sent).toHaveLength(before);

      await user.type(input, "typed-after");
      await user.click(within(form).getByRole("button", { name: "Save" }));
      await waitFor(() => expect(form).not.toBeInTheDocument());
      expect(JSON.stringify(sent.at(-1))).toContain("typed-after");
    }
  );

  it("still needs the secret after a second reload that changes no address or account", async () => {
    const user = userEvent.setup();
    const created = await createConnectorInstance({
      connector: "active-directory",
      display_name: "Example Contested",
      fields: DIRECTORY,
    });
    renderPage();
    const form = await openForm(
      user,
      /Example Contested/,
      "Active Directory · Example Contested"
    );
    const password = within(form).getByLabelText(/Bind password/);
    const save = within(form).getByRole("button", { name: "Save" });
    await user.type(password, "typed-before");
    const moved = await patchConnectorInstance(created, {
      fields: { ad_use_ssl: false, ad_bind_password: "their-password" },
    });
    await user.click(save);
    await waitFor(() => expect(password).toHaveValue(""));

    await user.type(password, "typed-after");
    await patchConnectorInstance(moved, { fields: { ad_page_size: 200 } });
    await user.click(save);
    await waitFor(() =>
      expect(within(form).getByLabelText(/Page size/)).toHaveValue(200)
    );
    expect(password).toHaveValue("typed-after");

    await user.clear(password);
    expect(password).toBeRequired();
    await user.click(save);
    expect(password).toBeInvalid();
    expect(password).toHaveAccessibleDescription(
      expect.stringContaining("Enter it again.")
    );
  });

  it("keeps a typed secret when someone else changed no address or account", async () => {
    const user = userEvent.setup();
    const created = await createConnectorInstance({
      connector: "jira",
      display_name: "Example Contested",
      fields: TRACKER,
    });
    renderPage();
    const form = await openForm(
      user,
      /Example Contested/,
      "Jira · Example Contested"
    );
    const token = within(form).getByLabelText(/API token/);
    await user.type(token, "typed-before");
    await patchConnectorInstance(created, {
      fields: { jira_start_date: "2024-01-01" },
    });
    await user.click(within(form).getByRole("button", { name: "Save" }));

    await within(form).findByText(/Someone else changed this connector/);
    expect(token).toHaveValue("typed-before");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(form).not.toBeInTheDocument());
  });

  it("keeps the form and its text when a later read of the list fails", async () => {
    const user = userEvent.setup();
    const client = renderPage();
    const form = await FORMS.add(user);
    await user.type(within(form).getByLabelText(/^Name/), "Example Lab");
    server.use(
      http.get(
        `${CONNECTORS_BASE}/connectors`,
        () => new HttpResponse(null, { status: 503 })
      )
    );

    await act(() => client.invalidateQueries({ queryKey: INSTANCES_KEY }));

    expect(
      await screen.findByText(
        "Some connector details did not load. The page tries again by itself."
      )
    ).toBeInTheDocument();
    expect(form).toBeInTheDocument();
    expect(within(form).getByLabelText(/^Name/)).toHaveValue("Example Lab");
    expect(
      screen.getByRole("row", { name: /Example Corp/, hidden: true })
    ).toBeInTheDocument();
  });

  it("lists the connectors that only the health read knows, also while the settings are read again", async () => {
    server.use(
      http.get(
        `${CONNECTORS_BASE}/connectors`,
        () => new HttpResponse(null, { status: 503 })
      )
    );
    const client = renderPage();
    expect(await rowOf(/^Zoom —/)).toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Some connector details did not load. The page tries again by itself."
    );
    server.use(
      http.get(`${CONNECTORS_BASE}/connectors`, () => new Promise(() => {}))
    );

    act(() => {
      void client.invalidateQueries({ queryKey: INSTANCES_KEY });
    });
    await waitFor(() => expect(client.isFetching()).toBeGreaterThan(0));

    expect(screen.getByRole("row", { name: /^Zoom —/ })).toBeInTheDocument();
    expect(screen.getByRole("alert")).toBeInTheDocument();
  });

  it("shows the error page, not an empty list, when neither read knows a connector", async () => {
    server.use(
      http.get(
        `${CONNECTORS_BASE}/connectors`,
        () => new HttpResponse(null, { status: 503 })
      ),
      http.get(`${CONNECTORS_BASE}/connector-health`, () =>
        HttpResponse.json({
          as_of: new Date().toISOString(),
          history_available: true,
          connectors: [],
        })
      )
    );
    renderPage();

    expect(
      await screen.findByText("The list of connectors did not load.")
    ).toBeInTheDocument();
    expect(screen.queryByText("No connectors yet.")).toBeNull();
  });

  it("says that someone removed the connector when Save finds none", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await FORMS.edit(user);
    const list = await listConnectorInstances();
    server.use(
      http.get(`${CONNECTORS_BASE}/connectors`, () =>
        HttpResponse.json({
          instances: list.filter((row) => row.display_name !== "Example Corp"),
        })
      ),
      http.patch(
        `${CONNECTORS_BASE}/connectors/:connector/:sourceId`,
        () => new HttpResponse(null, { status: 404 })
      )
    );
    await user.type(within(form).getByLabelText(/^Name/), " 2");
    await user.click(within(form).getByRole("button", { name: "Save" }));

    expect(
      await within(form).findByText(
        "Someone removed this connector. Close this form."
      )
    ).toBeInTheDocument();
  });

  it("keeps what the admin types while a save that is refused as old is on its way", async () => {
    const user = userEvent.setup();
    const answer = Promise.withResolvers<void>();
    server.use(
      http.patch(
        `${CONNECTORS_BASE}/connectors/:connector/:sourceId`,
        async () => {
          await answer.promise;
          return new HttpResponse(null, { status: 412 });
        }
      )
    );
    renderPage();
    const form = await openForm(
      user,
      /Jira\s*Example Shared/,
      "Jira · Example Shared"
    );
    const name = within(form).getByLabelText(/^Name/);
    const email = within(form).getByLabelText(/Email/);
    await user.type(name, " 2");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await user.type(name, "3");
    await user.clear(email);
    await user.type(email, "typed@example.com");
    answer.resolve();

    await within(form).findByText(/Someone else changed this connector/);
    expect(name).toHaveValue("Example Shared 23");
    expect(email).toHaveValue("typed@example.com");
  });

  it("moves the focus to the row after a save from the banner, and after a sync starts", async () => {
    const user = fakeTimers();
    renderPage();
    await addGitHub(user, "Example Lab", "bad-token");
    await settleChecks();
    const row = /GitHub\s*Example Lab/;
    await user.click(await rowOf(row));
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    const form = await screen.findByRole("dialog", { name: /^Edit GitHub/ });
    await user.type(
      within(form).getByLabelText(/Access token/),
      "example-token"
    );
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await waitFor(async () => expect(await rowOf(row)).toHaveFocus());

    const corp = /GitHub\s*Example Corp/;
    await user.click(
      within(await rowOf(corp)).getByRole("button", { name: "Sync now" })
    );
    await user.click(
      within(
        await screen.findByRole("dialog", { name: "Start sync now?" })
      ).getByRole("button", { name: "Sync now" })
    );
    await waitFor(async () => expect(await rowOf(corp)).toHaveFocus());
  });

  it("keeps the form in the dialog until the dialog is gone", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await FORMS.edit(user);
    const finished = Promise.withResolvers<void>();
    Element.prototype.getAnimations = () =>
      [{ finished: finished.promise }] as unknown as Animation[];
    try {
      await user.click(within(form).getByRole("button", { name: "Cancel" }));

      expect(form).toBeInTheDocument();
      expect(within(form).getByLabelText(/^Name/)).toHaveValue("Example Corp");
    } finally {
      finished.resolve();
      Reflect.deleteProperty(Element.prototype, "getAnimations");
    }
  });

  it("opens another connector with a clean form before the last dialog is gone", async () => {
    const user = userEvent.setup();
    renderPage();
    const github = await FORMS.edit(user);
    await user.type(
      within(github).getByLabelText(/Access token/),
      "example-token"
    );
    const finished = Promise.withResolvers<void>();
    Element.prototype.getAnimations = () =>
      [{ finished: finished.promise }] as unknown as Animation[];
    try {
      await user.click(within(github).getByRole("button", { name: "Cancel" }));
      await user.click(await screen.findByRole("button", { name: "Discard" }));
      fireEvent.click(
        within(
          screen.getByRole("row", {
            name: /Jira\s*Example Shared/,
            hidden: true,
          })
        ).getByRole("button", { name: /More actions/, hidden: true })
      );
      fireEvent.click(
        await screen.findByRole("menuitem", { name: "Edit", hidden: true })
      );

      const jira = await screen.findByRole("dialog", {
        name: "Edit Jira · Example Shared",
      });
      expect(jira).toBe(github);
      expect(within(jira).getByLabelText(/API token/)).toHaveValue("");
    } finally {
      finished.resolve();
      Reflect.deleteProperty(Element.prototype, "getAnimations");
    }
  });

  it("says only Saved when a save starts no check", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await FORMS.edit(user);
    const corp = (await listConnectorInstances()).find(
      (row) => row.display_name === "Example Corp"
    );
    server.use(
      http.patch(`${CONNECTORS_BASE}/connectors/:connector/:sourceId`, () =>
        HttpResponse.json(corp)
      )
    );
    await user.click(within(form).getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(toast).toHaveBeenCalledWith({ type: "success", title: "Saved" })
    );
  });

  it("keeps the reason of a failed removal while the list is read again", async () => {
    const user = userEvent.setup();
    server.use(
      http.delete(
        `${CONNECTORS_BASE}/connectors/:connector/:sourceId`,
        () => new HttpResponse(null, { status: 503 })
      )
    );
    const client = renderPage();
    await removeRow(user, /GitHub\s*Example Corp/);
    const confirm = await screen.findByRole("dialog", { name: /^Remove / });
    const reason = await within(confirm).findByRole("alert");
    server.use(
      http.get(`${CONNECTORS_BASE}/connectors`, () => new Promise(() => {}))
    );

    act(() => {
      void client.invalidateQueries({ queryKey: INSTANCES_KEY });
    });
    await waitFor(() => expect(client.isFetching()).toBeGreaterThan(0));

    expect(reason).toBeInTheDocument();
    expect(
      within(confirm).getByRole("button", { name: "Remove" })
    ).toBeEnabled();
  });

  it("removes a connector after a confirmation that names the effect", async () => {
    const user = userEvent.setup();
    renderPage();

    await user.click(
      within(await menuOf(user, /GitHub\s*Example Corp/)).getByRole(
        "menuitem",
        {
          name: "Remove",
        }
      )
    );
    const confirm = await screen.findByRole("dialog", {
      name: "Remove GitHub · Example Corp?",
    });
    expect(confirm).toHaveAccessibleDescription(
      "Its syncs stop, and its data no longer shows in analytics."
    );
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));

    await waitFor(() =>
      expect(
        screen.queryByRole("row", { name: /Example Corp/ })
      ).not.toBeInTheDocument()
    );
    expect(
      screen.queryByRole("row", { name: /github-example-corp/ })
    ).not.toBeInTheDocument();
    expect(toastsOf(toast, "success")).toEqual([
      expect.objectContaining({ title: "Removed GitHub · Example Corp." }),
    ]);
  });

  async function removeExampleShared(user: UserEvent) {
    await user.click(
      within(await menuOf(user, /Jira\s*Example Shared/)).getByRole(
        "menuitem",
        { name: "Remove" }
      )
    );
    const confirm = await screen.findByRole("dialog", {
      name: "Remove Jira · Example Shared?",
    });
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));
    return confirm;
  }

  it("asks again when someone else changed the connector, and removes it on the next Remove", async () => {
    const user = userEvent.setup();
    renderPage();
    const confirm = await removeExampleShared(user);

    expect(
      await within(confirm).findByText(
        "Someone else changed this connector. Remove it anyway?"
      )
    ).toBeInTheDocument();
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));

    await waitFor(() => expect(confirm).not.toBeInTheDocument());
    expect(
      screen.queryByRole("row", { name: /Example Shared/ })
    ).not.toBeInTheDocument();
    expect(toastsOf(toast, "success")).toEqual([
      expect.objectContaining({ title: "Removed Jira · Example Shared." }),
    ]);
  });

  it.each([404, 412])(
    "closes the confirmation when a %i shows that someone else removed the connector",
    async (status) => {
      const user = userEvent.setup();
      renderPage();
      await rowOf(/Jira\s*Example Shared/);
      server.use(
        http.delete(
          `${CONNECTORS_BASE}/connectors/:connector/:sourceId`,
          () => {
            server.use(
              http.get(`${CONNECTORS_BASE}/connectors`, () =>
                HttpResponse.json({ instances: [] })
              )
            );
            return new HttpResponse(null, { status });
          }
        )
      );
      const confirm = await removeExampleShared(user);

      await waitFor(() => expect(confirm).not.toBeInTheDocument());
      expect(toastsOf(toast, "success")).toEqual([]);
    }
  );
});
