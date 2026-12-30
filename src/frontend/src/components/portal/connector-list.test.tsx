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

vi.mock("@/api/fetch-with-auth", () => ({
  fetchWithAuth: (input: string, init?: RequestInit) =>
    fetch(new URL(input, window.location.origin), init),
}));
vi.mock("@/auth/use-auth", () => ({ useAuth: () => ({ session: null }) }));
vi.mock("@/queries/identity-me", () => ({
  useMe: () => ({ data: undefined }),
}));
vi.mock("@gears-frontx/ui-kit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@gears-frontx/ui-kit")>()),
  toast: { add: toast },
}));

import type { ConnectorHealth } from "@/api/connector-health-client";
import {
  createConnectorInstance,
  getConnectorInstance,
  patchConnectorInstance,
  type JsonValue,
} from "@/api/connector-instances-client";
import { CONNECTORS_BASE } from "@/api/connectors-client";
import { createConnectorMocks } from "@/mocks/connectors";
import { HEALTH_KEY } from "@/queries/connector-instances";
import { restoreRealTimers } from "@/test/real-timers";
import { toastsOf } from "@/test/toast";

import { ConnectorHealthPane } from "./connector-health";

let mocks = createConnectorMocks();
const server = setupServer();
beforeAll(() => server.listen({ onUnhandledRequest: "error" }));
beforeEach(() => {
  toast.mockReset();
  mocks = createConnectorMocks();
  server.use(...mocks.handlers);
});
afterEach(() => {
  restoreRealTimers();
  server.resetHandlers();
});
afterAll(() => server.close());

function renderPage({ retry = 0 } = {}) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry }, mutations: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <ConnectorHealthPane />
    </QueryClientProvider>
  );
  return client;
}

const rowOf = (name: RegExp) => screen.findByRole("row", { name });

const HEALTH = `${CONNECTORS_BASE}/connector-health`;
const INSTANCE = `${CONNECTORS_BASE}/connectors/:connector/:sourceId`;
const CORP = { connector: "github", source_id: "github-example-corp" };

const healthAnswer = (...connectors: ConnectorHealth[]) =>
  HttpResponse.json({
    as_of: new Date().toISOString(),
    checked_at: new Date().toISOString(),
    history_available: true,
    sync_actions_available: true,
    connectors,
  });
const refused = (status: number) => () => new HttpResponse(null, { status });

const CORP_ROW: ConnectorHealth = {
  ...CORP,
  title: "GitHub",
  display_name: "Example Corp",
  read_only: false,
  configured: true,
  condition: { connection: { state: "confirmed" }, pause: null },
  actions: ["sync_now", "pause"],
};

const SYNCING = /^(Queued|Bronze|Silver|Identity|Gold)/;

const stateOf = async (name: RegExp) =>
  within(await rowOf(name)).getAllByRole("cell")[3].textContent;

async function expectState(name: RegExp, state: string | RegExp) {
  await waitFor(async () => expect(await stateOf(name)).toMatch(state));
}

async function startSync(user: UserEvent, row: RegExp) {
  await user.click(
    within(await rowOf(row)).getByRole("button", { name: "Sync now" })
  );
  const confirm = await screen.findByRole("dialog", {
    name: "Start sync now?",
  });
  await user.click(within(confirm).getByRole("button", { name: "Sync now" }));
  return confirm;
}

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
  const dialog = await screen.findByRole("dialog", { name: `Edit ${title}` });
  await within(dialog).findByRole("button", { name: "Save" });
  return dialog;
}

async function addGitHub(user: UserEvent, name: string, token: string) {
  await user.click(
    await screen.findByRole("button", { name: "Add connector" })
  );
  const picker = await screen.findByRole("dialog", { name: "Add connector" });
  await user.click(
    await within(picker).findByRole("button", { name: /^GitHub$/ })
  );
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

async function openPicker(user: UserEvent) {
  await user.click(
    await screen.findByRole("button", { name: "Add connector" })
  );
  const picker = await screen.findByRole("dialog", { name: "Add connector" });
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
  return { picker, groups };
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
  await user.click(
    await within(picker).findByRole("button", { name: /^Zoom$/ })
  );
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
  it("shows the rows of the health answer in its order, and asks for nothing else", async () => {
    const reads: string[] = [];
    server.events.on("request:start", ({ request }) => {
      reads.push(new URL(request.url).pathname);
    });
    const names = ["Example C", "Example A", "Example B"];
    server.use(
      http.get(HEALTH, () =>
        healthAnswer(
          ...names.map((display_name) => ({
            ...CORP_ROW,
            source_id: display_name,
            display_name,
          }))
        )
      )
    );
    renderPage();
    await rowOf(/Example A/);
    server.events.removeAllListeners();

    expect(
      screen
        .getAllByRole("row", { name: /^GitHub/ })
        .map((row) => within(row).getAllByRole("cell")[1].textContent)
    ).toEqual(names);
    expect(new Set(reads)).toEqual(new Set([HEALTH]));
  });

  it("follows a sync from Sync now to its end", async () => {
    const user = fakeTimers();
    renderPage();
    const row = /GitHub\s*Example Corp/;
    await expectState(row, /^Failed · /);

    await startSync(user, row);
    await expectState(row, /^Queued/);
    await act(() => vi.advanceTimersByTimeAsync(6_000));
    await expectState(row, "Bronze");
    await act(() => vi.advanceTimersByTimeAsync(16_000));
    await expectState(row, "Ready");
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
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await settleChecks();

    const confirm = await startSync(user, /GitHub\s*Example Renamed/);
    expect(confirm).toHaveTextContent("GitHub · Example Renamed");
    expect(confirm).not.toHaveTextContent(/github-example-corp|Example Corp\b/);
  });

  it("says that a sync did not start", async () => {
    const user = userEvent.setup();
    server.use(http.post(`${INSTANCE}/syncs`, refused(409)));
    renderPage();

    const confirm = await startSync(user, /GitHub\s*Example Corp/);

    expect(
      await within(confirm).findByText("Could not start the sync.")
    ).toBeInTheDocument();
  });

  it("says how to start when there is no connector", async () => {
    server.use(http.get(HEALTH, () => healthAnswer()));
    renderPage();

    expect(await screen.findByText("No connectors yet.")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Add connector" })
    ).toBeInTheDocument();
  });
});

describe("a refresh of the list", () => {
  const NOTICE = "Could not refresh. Showing the last loaded data.";
  const REFRESH_MS = 60_000;

  const passMinute = () =>
    act(() => vi.advanceTimersByTimeAsync(REFRESH_MS + 5_000));

  it("shows the error page, not the notice, when the first read fails", async () => {
    server.use(http.get(HEALTH, refused(503)));
    renderPage();

    expect(
      await screen.findByRole("button", { name: /retry/i })
    ).toBeInTheDocument();
    expect(screen.queryByText(NOTICE)).toBeNull();
    expect(screen.queryByRole("table")).toBeNull();
  });

  it("keeps the rows, says so after the retry, and goes on until a read passes", async () => {
    fakeTimers();
    let fails = false;
    let failedReads = 0;
    server.use(
      http.get(HEALTH, () => {
        if (!fails) return healthAnswer(CORP_ROW);
        failedReads += 1;
        return refused(503)();
      })
    );
    renderPage({ retry: 1 });
    await rowOf(/GitHub\s*Example Corp/);

    fails = true;
    await passMinute();
    expect(await screen.findByText(NOTICE)).toBeVisible();
    expect(await rowOf(/GitHub\s*Example Corp/)).toBeVisible();
    expect(failedReads).toBe(2);

    await passMinute();
    expect(failedReads).toBe(4);

    fails = false;
    await passMinute();
    await waitFor(() => expect(screen.queryByText(NOTICE)).toBeNull());
  });

  it("reads again on Retry", async () => {
    const user = userEvent.setup();
    const client = renderPage();
    await rowOf(/GitHub\s*Example Corp/);
    server.use(http.get(HEALTH, refused(503), { once: true }));
    await act(() => client.invalidateQueries({ queryKey: HEALTH_KEY }));
    expect(await screen.findByText(NOTICE)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "Retry" }));

    await waitFor(() => expect(screen.queryByText(NOTICE)).toBeNull());
  });
});

describe("the reads of a dialog", () => {
  it.each([
    ["Edit", "Edit GitHub · Example Corp", "Save"],
    ["Remove", "Remove GitHub · Example Corp?", "Remove"],
  ])(
    "shows a failed read in the %s dialog, and goes on after Retry",
    async (action, title, submit) => {
      const user = userEvent.setup();
      server.use(http.get(INSTANCE, refused(503), { once: true }));
      renderPage();
      await user.click(
        within(await menuOf(user, /GitHub\s*Example Corp/)).getByRole(
          "menuitem",
          { name: action }
        )
      );
      const dialog = await screen.findByRole("dialog", { name: title });

      await user.click(
        await within(dialog).findByRole("button", { name: /retry/i })
      );

      await waitFor(() =>
        expect(
          within(dialog).getByRole("button", { name: submit })
        ).toBeEnabled()
      );
    }
  );

  it("shows a failed read of the catalog in the picker, and leaves the list as it is", async () => {
    const user = userEvent.setup();
    server.use(
      http.get(`${CONNECTORS_BASE}/connector-catalog`, refused(503), {
        once: true,
      })
    );
    renderPage();
    const { picker } = await openPicker(user);

    const retry = await within(picker).findByRole("button", { name: /retry/i });
    expect(
      screen.getByRole("row", { name: /GitHub\s*Example Corp/, hidden: true })
    ).toBeInTheDocument();
    await user.click(retry);
    expect(
      await within(picker).findByRole("button", { name: /^GitHub$/ })
    ).toBeVisible();
  });

  it("says in the edit dialog that someone removed the connector, and reads the list again", async () => {
    const user = userEvent.setup();
    renderPage();
    const menu = await menuOf(user, /GitHub\s*Example Corp/);
    server.use(
      http.get(INSTANCE, refused(404)),
      http.get(HEALTH, () => healthAnswer())
    );
    await user.click(within(menu).getByRole("menuitem", { name: "Edit" }));

    expect(
      await screen.findByText(
        "Someone removed this connector. Close this form."
      )
    ).toBeVisible();
    expect(screen.queryByRole("button", { name: /retry/i })).toBeNull();
    expect(await screen.findByText("No connectors yet.")).toBeInTheDocument();

    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Add connector" })
      ).toHaveFocus()
    );
  });

  it("keeps focus inside an open dialog when the list empties", async () => {
    const user = userEvent.setup();
    server.use(http.get(HEALTH, () => healthAnswer(CORP_ROW)));
    renderPage();
    const add = await screen.findByRole("button", { name: "Add connector" });
    await user.click(add);
    await screen.findByRole("dialog");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(add).toHaveFocus());

    const menu = await menuOf(user, /GitHub\s*Example Corp/);
    server.use(
      http.get(INSTANCE, refused(404)),
      http.get(HEALTH, () => healthAnswer())
    );
    await user.click(within(menu).getByRole("menuitem", { name: "Edit" }));
    await screen.findByText("No connectors yet.");

    expect(screen.getByRole("dialog")).toContainElement(
      document.activeElement as HTMLElement
    );
  });

  it("closes the remove dialog and reads the list again when someone removed the connector", async () => {
    const user = userEvent.setup();
    renderPage();
    const menu = await menuOf(user, /GitHub\s*Example Corp/);
    server.use(
      http.get(INSTANCE, refused(404)),
      http.get(HEALTH, () => healthAnswer())
    );
    await user.click(within(menu).getByRole("menuitem", { name: "Remove" }));

    expect(await screen.findByText("No connectors yet.")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(toast).not.toHaveBeenCalled();
  });
});

describe("adding and changing a connector", () => {
  it("closes the form, says the check runs, and offers Sync now by itself once it passes", async () => {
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
    const row = /GitHub\s*Example Lab/;
    const created = await rowOf(row);
    expect(within(created).getByText("Checking connection…")).toBeVisible();
    expect(
      within(created).getByRole("button", { name: "Sync now" })
    ).toBeDisabled();

    await settleChecks();
    await waitFor(async () =>
      expect(
        within(await rowOf(row)).queryByText("Checking connection…")
      ).toBeNull()
    );
    await expectState(row, SYNCING);
  });

  it("shows the new row, and moves the focus to it, only with the next health answer", async () => {
    const user = userEvent.setup();
    renderPage();
    await rowOf(/GitHub\s*Example Corp/);
    const answer = Promise.withResolvers<void>();
    server.use(http.get(HEALTH, () => answer.promise));
    const form = await addGitHub(user, "Example Lab", "example-token");
    await waitFor(() =>
      expect(
        within(form).getByRole("button", { name: "Save" })
      ).toHaveAttribute("aria-busy", "true")
    );
    expect(
      screen.queryByRole("row", { name: /Example Lab/, hidden: true })
    ).toBeNull();

    answer.resolve();

    await waitFor(async () =>
      expect(await rowOf(/GitHub\s*Example Lab/)).toHaveFocus()
    );
  });

  it("takes the state of a changed row from the health answer, not from the save answer", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await FORMS.edit(user);
    const answer = await getConnectorInstance(CORP);
    server.use(
      http.patch(INSTANCE, () =>
        HttpResponse.json({
          ...answer,
          display_name: "Example Answer",
          condition: { connection: { state: "checking" } },
        })
      )
    );
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(form).not.toBeInTheDocument());

    const row = await rowOf(/GitHub\s*Example Corp/);
    expect(within(row).queryByText("Checking connection…")).toBeNull();
    expect(screen.queryByText("Example Answer")).toBeNull();
  });

  it("shows a new bundled connector with its main one, and starts the first sync of both when the check passes", async () => {
    const user = fakeTimers();
    renderPage();
    await addZoom(user, "Example Meet");

    const main = /^Zoom\s*Example Meet/;
    const bundled = /Zoom Joined Meetings\s*Example Meet/;
    expect(await rowOf(bundled)).toHaveTextContent("Included with Zoom");
    await settleChecks();
    for (const row of [main, bundled]) await expectState(row, SYNCING);
    const rows = screen.getAllByRole("row");
    expect(rows[rows.indexOf(await rowOf(main)) + 1]).toBe(
      await rowOf(bundled)
    );

    await act(() => vi.advanceTimersByTimeAsync(22_000));
    for (const row of [main, bundled]) await expectState(row, "Ready");
  });

  it("shows the reason of a refused token and lets the admin fix it", async () => {
    const user = fakeTimers();
    renderPage();
    await addGitHub(user, "Example Lab", "bad-token");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await settleChecks();
    const row = /GitHub\s*Example Lab/;
    const reason = "GitHub refused the credentials.";
    await waitFor(async () =>
      expect(
        within(await rowOf(row)).getByText("Connection failed")
      ).toBeVisible()
    );
    expect(await stateOf(row)).toBe("Never synced");
    expect(within(await rowOf(row)).queryByText(reason)).toBeNull();

    await user.click(await rowOf(row));
    expect(await screen.findByRole("alert")).toHaveTextContent(reason);

    const form = await openForm(user, row, "GitHub · Example Lab");
    expect(within(form).getByText(reason)).toBeVisible();
    await user.type(within(form).getByLabelText(/Access token/), "good-token");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await settleChecks();

    await expectState(row, SYNCING);
  });

  it("says nothing about a failed sync in the edit form", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await openForm(
      user,
      /GitHub\s*Example Corp/,
      "GitHub · Example Corp"
    );

    expect(within(form).queryByText(/failed/i)).toBeNull();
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
      expect(await rowOf(/Jira\s*Example Ops/)).toHaveFocus()
    );
  });

  it("moves the focus to Add connector after the last row is removed", async () => {
    const user = userEvent.setup();
    let removed = false;
    server.use(
      http.get(HEALTH, () => healthAnswer(...(removed ? [] : [CORP_ROW]))),
      http.delete(INSTANCE, () => {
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

  async function confirmRemoval(user: UserEvent, dialog: HTMLElement) {
    const remove = within(dialog).getByRole("button", { name: "Remove" });
    await waitFor(() => expect(remove).toBeEnabled());
    await user.click(remove);
  }

  async function removeRow(user: UserEvent, row: RegExp) {
    await user.click(
      within(await menuOf(user, row)).getByRole("menuitem", { name: "Remove" })
    );
    await confirmRemoval(
      user,
      await screen.findByRole("dialog", { name: /^Remove / })
    );
  }

  it("reads the error of a field as the description of its input", async () => {
    const user = userEvent.setup();
    renderPage();
    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    const picker = await screen.findByRole("dialog", { name: "Add connector" });
    await user.click(
      await within(picker).findByRole("button", { name: /^GitHub$/ })
    );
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
    await confirmRemoval(user, confirm);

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
    await user.click(
      await within(picker).findByRole("button", { name: /^GitHub$/ })
    );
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
    await user.click(
      await within(picker).findByRole("button", { name: /^GitHub$/ })
    );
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
    await user.click(
      await within(picker).findByRole("button", { name: /^GitHub$/ })
    );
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
    await user.click(
      await within(picker).findByRole("button", { name: /^GitHub$/ })
    );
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
        await within(picker).findByRole("button", { name: /^GitHub$/ })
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
    const { picker, groups } = await openPicker(user);
    const search = await within(picker).findByRole("searchbox", {
      name: "Search connectors",
    });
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
    const { picker } = await openPicker(user);
    const search = await within(picker).findByRole("searchbox", {
      name: "Search connectors",
    });
    await waitFor(() => expect(search).toHaveFocus());

    await user.keyboard("jira{Tab}{Enter}");

    expect(
      await screen.findByRole("dialog", { name: "Add Jira" })
    ).toBeInTheDocument();
  });

  it("puts what only an operator can add after the rest of its group, says it once, and keeps it in reach of the keyboard", async () => {
    const user = userEvent.setup();
    renderPage();
    const { picker, groups } = await openPicker(user);
    const search = await within(picker).findByRole("searchbox", {
      name: "Search connectors",
    });
    await user.type(search, "git");

    expect(groups()).toEqual([
      [
        "Git",
        ["Bitbucket Cloud", "GitHub", "GitLabAsk your operator to add it"],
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
    server.use(http.get(HEALTH, refused(503)));

    await act(() => client.invalidateQueries({ queryKey: HEALTH_KEY }));

    expect(await screen.findByText(/^Could not refresh/)).toBeInTheDocument();
    expect(form).toBeInTheDocument();
    expect(within(form).getByLabelText(/^Name/)).toHaveValue("Example Lab");
  });

  it("says that someone removed the connector when Save finds none", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await FORMS.edit(user);
    server.use(
      http.get(INSTANCE, refused(404)),
      http.patch(INSTANCE, refused(404))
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

  it("moves the focus to the row after a save from the banner, and to the sync button after a sync starts", async () => {
    const user = fakeTimers();
    renderPage();
    await addGitHub(user, "Example Lab", "bad-token");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await settleChecks();
    const row = /GitHub\s*Example Lab/;
    await user.click(await rowOf(row));
    await user.click(
      within(await screen.findByRole("alert")).getByRole("button", {
        name: "Edit",
      })
    );
    const form = await screen.findByRole("dialog", { name: /^Edit GitHub/ });
    await user.type(
      await within(form).findByLabelText(/Access token/),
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
    await waitFor(async () =>
      expect(
        within(await rowOf(corp)).getByRole("button", {
          name: /Starting|Cancel sync/,
        })
      ).toHaveFocus()
    );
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
      expect(await within(jira).findByLabelText(/API token/)).toHaveValue("");
    } finally {
      finished.resolve();
      Reflect.deleteProperty(Element.prototype, "getAnimations");
    }
  });

  it("says only Saved when a save starts no check", async () => {
    const user = userEvent.setup();
    renderPage();
    const form = await FORMS.edit(user);
    const corp = await getConnectorInstance(CORP);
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
    server.use(http.get(HEALTH, () => new Promise(() => {})));

    act(() => {
      void client.invalidateQueries({ queryKey: HEALTH_KEY });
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
      "This also removes GitHub Directory. Their syncs stop, and their data no longer shows in analytics."
    );
    await confirmRemoval(user, confirm);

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
    await confirmRemoval(user, confirm);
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
    await confirmRemoval(user, confirm);

    await waitFor(() => expect(confirm).not.toBeInTheDocument());
    expect(
      screen.queryByRole("row", { name: /Example Shared/ })
    ).not.toBeInTheDocument();
    expect(toastsOf(toast, "success")).toEqual([
      expect.objectContaining({ title: "Removed Jira · Example Shared." }),
    ]);
  });

  describe("when the fetched connector has another name than its row", () => {
    async function openRenamed(user: UserEvent) {
      const fetched = await getConnectorInstance(CORP);
      const production = {
        ...fetched,
        display_name: "Production",
        revision: "2",
      };
      server.use(
        http.get(HEALTH, () =>
          healthAnswer({ ...CORP_ROW, display_name: "Sandbox" })
        ),
        http.get(INSTANCE, () => HttpResponse.json(production))
      );
      const client = renderPage();
      await user.click(
        within(await menuOf(user, /GitHub\s*Sandbox/)).getByRole("menuitem", {
          name: "Remove",
        })
      );
      const confirm = await screen.findByRole("dialog", {
        name: "Remove GitHub · Production?",
      });
      return { client, confirm, production };
    }

    it("names and removes the fetched connector", async () => {
      const user = userEvent.setup();
      const { confirm } = await openRenamed(user);
      const sent: unknown[] = [];
      server.use(
        http.delete(INSTANCE, ({ request, params }) => {
          sent.push([params.sourceId, request.headers.get("If-Match")]);
          return new HttpResponse(null, { status: 204 });
        })
      );
      await confirmRemoval(user, confirm);

      await waitFor(() =>
        expect(toastsOf(toast, "success")).toEqual([
          expect.objectContaining({ title: "Removed GitHub · Production." }),
        ])
      );
      expect(sent).toEqual([[CORP.source_id, '"2"']]);
    });

    it("takes no confirmation while it reads the connector again", async () => {
      const user = userEvent.setup();
      const { client, confirm, production } = await openRenamed(user);
      const button = within(confirm).getByRole("button", { name: "Remove" });
      const read = Promise.withResolvers<void>();
      server.use(
        http.get(INSTANCE, async () => {
          await read.promise;
          return HttpResponse.json({ ...production, display_name: "Live" });
        })
      );

      act(() => {
        void client.refetchQueries({ queryKey: ["connector-instance"] });
      });
      await waitFor(() => expect(button).toBeDisabled());
      expect(confirm).toHaveAccessibleName("Remove GitHub · Production?");

      read.resolve();
      await waitFor(() => expect(button).toBeEnabled());
      expect(confirm).toHaveAccessibleName("Remove GitHub · Live?");
    });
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
            server.use(http.get(INSTANCE, refused(404)));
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
