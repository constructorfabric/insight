// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { format } from "date-fns";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";

vi.mock("@/auth/use-auth", () => ({ useAuth: () => ({ session: null }) }));
vi.mock("@/api/api-tokens-client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/api/api-tokens-client")>()),
  listApiTokens: vi.fn(),
  createApiToken: vi.fn(),
  revokeApiToken: vi.fn(),
}));

import * as client from "@/api/api-tokens-client";
import type { ApiTokenEntry, ApiTokenPage } from "@/api/api-tokens-client";

import { ApiTokensView } from "./api-tokens-view";

const list = vi.mocked(client.listApiTokens);
const create = vi.mocked(client.createApiToken);
const revoke = vi.mocked(client.revokeApiToken);

const DAY_MS = 86_400_000;

function inDays(days: number): string {
  return new Date(Date.now() + days * DAY_MS).toISOString();
}

function entry(overrides: Partial<ApiTokenEntry> = {}): ApiTokenEntry {
  return {
    token_id: "t-1",
    label: "laptop",
    hint: "iapi_v1_0123ab******k3Fq",
    scopes: ["sql:read", "v3:api"],
    created_at: "2026-11-12T10:00:00Z",
    expires_at: "2099-11-12T10:00:00Z",
    ...overrides,
  };
}

function page(
  items: ApiTokenEntry[],
  next_cursor: string | null = null
): ApiTokenPage {
  return {
    items,
    page_info: { next_cursor, prev_cursor: null, limit: 25 },
  };
}

const SECRET = "iapi_synthetic-token-shown-once";

const CREATED = {
  token_id: "t-2",
  token: SECRET,
  label: "ci",
  hint: "iapi_v1_0123ac******once",
  scopes: ["sql:read"],
  created_at: "2026-11-12T10:00:00Z",
  expires_at: "2026-12-12T10:00:00Z",
};

function renderView() {
  const qc = new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: 0 },
      mutations: { retry: false },
    },
  });
  return render(
    <QueryClientProvider client={qc}>
      <ApiTokensView />
    </QueryClientProvider>
  );
}

function rowOf(label: string): HTMLElement {
  const row = screen.getByText(label).closest("tr");
  if (row === null) throw new Error(`no row for ${label}`);
  return row;
}

async function openCreateDialog(user: ReturnType<typeof userEvent.setup>) {
  renderView();
  await user.click(await screen.findByRole("button", { name: "Create token" }));
  return screen.findByRole("dialog");
}

async function chooseOption(
  user: ReturnType<typeof userEvent.setup>,
  combobox: HTMLElement,
  option: string
) {
  await user.click(combobox);
  await user.click(await screen.findByRole("option", { name: option }));
}

async function fillAndSubmit(
  user: ReturnType<typeof userEvent.setup>,
  dialog: HTMLElement
) {
  await user.type(within(dialog).getByLabelText("Name"), "  ci  ");
  await chooseOption(
    user,
    within(dialog).getByRole("combobox", { name: "Expires" }),
    "30 days"
  );
  await user.click(scopeBox(dialog, "SQL API"));
  await user.click(
    within(dialog).getByRole("button", { name: "Create token" })
  );
}

function scopeBox(dialog: HTMLElement, title: string): HTMLElement {
  return within(dialog).getByRole("checkbox", {
    name: (name) => name.startsWith(title),
  });
}

beforeEach(() => {
  list.mockReset();
  create.mockReset();
  revoke.mockReset();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("ApiTokensView", () => {
  it("lists each token's name, creation day, hint, status and expiry day", async () => {
    list.mockResolvedValue(page([entry()]));

    renderView();

    await screen.findByText("laptop");
    const row = rowOf("laptop");
    expect(within(row).getByText("Created 12 Nov 2026")).toBeInTheDocument();
    expect(
      within(row).getByText("iapi_v1_0123ab******k3Fq")
    ).toBeInTheDocument();
    expect(within(row).getByText("Active")).toBeInTheDocument();
    expect(within(row).getByText("12 Nov 2099")).toBeInTheDocument();
    expect(
      within(row)
        .getAllByText(/^(sql:read|v3:api)$/)
        .map((badge) => badge.textContent)
    ).toEqual(["v3:api", "sql:read"]);
    expect(list).toHaveBeenCalledWith(undefined, expect.anything());
  });

  it.each([
    [entry({ expires_at: inDays(3.5) }), "Expires in 4 d"],
    [entry({ expires_at: "2026-01-01T00:00:00Z" }), "Expired"],
  ])("marks the token's standing: %s", async (token, badge) => {
    list.mockResolvedValue(page([token]));

    renderView();

    await screen.findByText("laptop");
    expect(within(rowOf("laptop")).getByText(badge)).toBeInTheDocument();
  });

  it("loads the next page only while the server names a cursor", async () => {
    const user = userEvent.setup();
    list
      .mockResolvedValueOnce(page([entry()], "c-2"))
      .mockResolvedValueOnce(
        page([entry({ token_id: "t-9", label: "older" })])
      );

    renderView();
    await user.click(await screen.findByRole("button", { name: "Load more" }));

    expect(await screen.findByText("older")).toBeInTheDocument();
    expect(list).toHaveBeenLastCalledWith("c-2", expect.anything());
    expect(
      screen.queryByRole("button", { name: "Load more" })
    ).not.toBeInTheDocument();
  });

  it("says so when the admin has no tokens", async () => {
    list.mockResolvedValue(page([]));

    renderView();

    expect(await screen.findByText("No tokens to show")).toBeInTheDocument();
  });

  it("says so when the list cannot be read", async () => {
    list.mockRejectedValue(new Error("down"));

    renderView();

    expect(
      await screen.findByText("Tokens could not be loaded")
    ).toBeInTheDocument();
  });

  it("creates a token only once a name, a lifetime and a scope are chosen, and shows it once", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockResolvedValue(CREATED);

    const dialog = await openCreateDialog(user);
    const submit = within(dialog).getByRole("button", { name: "Create token" });
    expect(submit).toBeDisabled();
    await user.type(within(dialog).getByLabelText("Name"), "ci");
    expect(submit).toBeDisabled();
    expect(
      within(dialog).getByText(/POST \/api\/sql\/query/)
    ).toBeInTheDocument();

    await user.clear(within(dialog).getByLabelText("Name"));
    await fillAndSubmit(user, dialog);

    expect(create).toHaveBeenCalledWith({
      label: "ci",
      lifetime_days: 30,
      scopes: ["sql:read"],
    });
    expect(await within(dialog).findByDisplayValue(SECRET)).toBeInTheDocument();
    expect(
      within(dialog).getByText("You see this token only once")
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText(
        new RegExp(
          `${window.location.origin}/api/sql/query[\\s\\S]*Bearer ${SECRET}[\\s\\S]*SELECT 1 AS answer`
        )
      )
    ).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Done" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    expect(screen.queryByDisplayValue(SECRET)).not.toBeInTheDocument();
    await waitFor(() => expect(list).toHaveBeenCalledTimes(2));
  });

  it("sends the whole days up to a day picked in the calendar", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockResolvedValue(CREATED);

    const dialog = await openCreateDialog(user);
    await user.type(within(dialog).getByLabelText("Name"), "ci");
    const calendar = await openExpiryCalendar(user, dialog);
    await user.click(dayButton(calendar, inLocalDays(1)));
    await user.click(scopeBox(dialog, "SQL API"));
    await user.click(
      within(dialog).getByRole("button", { name: "Create token" })
    );

    expect(create).toHaveBeenCalledWith(
      expect.objectContaining({ label: "ci", lifetime_days: 1 })
    );
  });

  it("shows days before tomorrow in the expiry calendar as disabled", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(MID_MONTH);
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));

    const dialog = await openCreateDialog(user);
    const calendar = await openExpiryCalendar(user, dialog);

    expect(dayButton(calendar, inLocalDays(1))).toBeEnabled();
    expect(dayButton(calendar, inLocalDays(0))).toBeDisabled();
  });

  it("shows days more than a year ahead in the expiry calendar as disabled", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(MID_MONTH);
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    const last = inLocalDays(365);

    await openExpiryCalendar(user, await openCreateDialog(user));
    for (let month = 0; month < 12; month += 1) {
      await user.click(screen.getByRole("button", { name: /next month/i }));
    }

    const grid = screen.getByRole("grid");
    expect(dayButton(grid, last)).toBeEnabled();
    expect(dayButton(grid, inLocalDays(366))).toBeDisabled();
  });

  it("needs a scope before it creates a token, and sends the scopes in catalogue order", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockResolvedValue({ ...CREATED, scopes: ["v3:api", "v3:mcp"] });

    const dialog = await openCreateDialog(user);
    await user.type(within(dialog).getByLabelText("Name"), "agent");
    await chooseOption(
      user,
      within(dialog).getByRole("combobox", { name: "Expires" }),
      "30 days"
    );
    const submit = within(dialog).getByRole("button", { name: "Create token" });
    expect(submit).toBeDisabled();

    await user.click(scopeBox(dialog, "v3 MCP server"));
    await user.click(scopeBox(dialog, "v3 API"));
    await user.click(submit);

    expect(create).toHaveBeenCalledWith({
      label: "agent",
      lifetime_days: 30,
      scopes: ["v3:api", "v3:mcp"],
    });
  });

  it("aims each scope row at the visible checkbox so a toggle keeps the dialog's scroll", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));

    const dialog = await openCreateDialog(user);
    const box = scopeBox(dialog, "SQL API");
    const row = box.closest("label");
    if (row === null) throw new Error("no row for the SQL API scope");

    expect(row.control).toBe(box);
    await user.click(within(row).getByText("SQL API"));
    expect(box).toHaveAttribute("aria-checked", "true");
    await user.click(within(row).getByText("SQL API"));
    expect(box).toHaveAttribute("aria-checked", "false");
    expect(document.activeElement).not.toHaveAttribute("aria-hidden", "true");
  });

  it("scrolls the dialog to the top when it shows the new token", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockResolvedValue(CREATED);

    const dialog = await openCreateDialog(user);
    let scrollTop = 0;
    Object.defineProperty(dialog, "scrollTop", {
      configurable: true,
      get: () => scrollTop,
      set: (value: number) => {
        scrollTop = value;
      },
    });
    dialog.scrollTop = 480;
    await fillAndSubmit(user, dialog);
    await within(dialog).findByDisplayValue(SECRET);

    expect(dialog.scrollTop).toBe(0);
  });

  it("shows an example for each surface the new token reaches", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockResolvedValue({ ...CREATED, scopes: ["v3:api", "v3:mcp"] });

    const dialog = await openCreateDialog(user);
    await fillAndSubmit(user, dialog);
    await within(dialog).findByDisplayValue(SECRET);

    expect(within(dialog).getByText("Try the v3 API")).toBeInTheDocument();
    expect(
      within(dialog).getByText(new RegExp(`${window.location.origin}/mcp/v3`))
    ).toBeInTheDocument();
    expect(
      within(dialog).queryByText("Try the SQL API")
    ).not.toBeInTheDocument();
  });

  it("keeps the shown token on screen until the admin closes it", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockResolvedValue(CREATED);

    const dialog = await openCreateDialog(user);
    await fillAndSubmit(user, dialog);
    await within(dialog).findByDisplayValue(SECRET);

    await user.keyboard("{Escape}");

    expect(screen.getByRole("dialog")).toBeInTheDocument();
    expect(
      within(dialog).queryByRole("button", { name: "Close" })
    ).not.toBeInTheDocument();
  });

  it("copies the token and closes", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockResolvedValue(CREATED);

    const dialog = await openCreateDialog(user);
    await fillAndSubmit(user, dialog);
    await within(dialog).findByDisplayValue(SECRET);
    await user.click(
      within(dialog).getByRole("button", {
        name: "Copy to clipboard and close",
      })
    );

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    expect(await navigator.clipboard.readText()).toBe(SECRET);
  });

  it("stays open and asks for a manual copy when the clipboard refuses", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockResolvedValue(CREATED);

    const dialog = await openCreateDialog(user);
    await fillAndSubmit(user, dialog);
    await within(dialog).findByDisplayValue(SECRET);
    vi.spyOn(navigator.clipboard, "writeText").mockRejectedValueOnce(
      new Error("blocked")
    );
    await user.click(
      within(dialog).getByRole("button", {
        name: "Copy to clipboard and close",
      })
    );

    expect(
      await within(dialog).findByText(/copy it by hand/)
    ).toBeInTheDocument();
    expect(screen.getByDisplayValue(SECRET)).toBeInTheDocument();
  });

  it("copies the token from its field and keeps the dialog open", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockResolvedValue(CREATED);

    const dialog = await openCreateDialog(user);
    await fillAndSubmit(user, dialog);
    await within(dialog).findByDisplayValue(SECRET);
    await user.click(
      within(dialog).getByRole("button", { name: "Copy token" })
    );

    expect(await navigator.clipboard.readText()).toBe(SECRET);
    expect(
      await within(dialog).findByRole("button", { name: "Token copied" })
    ).toBeInTheDocument();
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("asks for a manual copy when the clipboard refuses the field copy", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockResolvedValue(CREATED);

    const dialog = await openCreateDialog(user);
    await fillAndSubmit(user, dialog);
    await within(dialog).findByDisplayValue(SECRET);
    vi.spyOn(navigator.clipboard, "writeText").mockRejectedValueOnce(
      new Error("blocked")
    );
    await user.click(
      within(dialog).getByRole("button", { name: "Copy token" })
    );

    expect(
      await within(dialog).findByText(/copy it by hand/)
    ).toBeInTheDocument();
    expect(
      within(dialog).getByRole("button", { name: "Copy token" })
    ).toBeInTheDocument();
  });

  it("keeps the dialog open with the reason when creation is refused", async () => {
    const user = userEvent.setup();
    list.mockResolvedValue(page([]));
    create.mockRejectedValue(new Error("refused"));

    const dialog = await openCreateDialog(user);
    await fillAndSubmit(user, dialog);

    expect(
      await within(dialog).findByText("The token could not be created")
    ).toBeInTheDocument();
  });

  it("revokes a token when the admin confirms", async () => {
    const user = userEvent.setup();
    list.mockResolvedValueOnce(page([entry()])).mockResolvedValue(page([]));
    revoke.mockResolvedValue(undefined);

    renderView();
    await user.click(
      await screen.findByRole("button", { name: "Actions for laptop" })
    );
    await user.click(
      await screen.findByRole("menuitem", { name: "Revoke token…" })
    );

    const dialog = await screen.findByRole("dialog");
    expect(
      within(dialog).getByText(/stop working within 5 seconds/)
    ).toBeInTheDocument();
    expect(within(dialog).queryByRole("combobox")).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Revoke" }));

    expect(revoke).toHaveBeenCalledWith("t-1");
    expect(await screen.findByText("No tokens to show")).toBeInTheDocument();
  });
});

const MID_MONTH = new Date(2026, 11, 9, 10, 0, 0);

function inLocalDays(days: number): Date {
  const today = new Date();
  return new Date(
    today.getFullYear(),
    today.getMonth(),
    today.getDate() + days
  );
}

async function openExpiryCalendar(
  user: ReturnType<typeof userEvent.setup>,
  dialog: HTMLElement
): Promise<HTMLElement> {
  await chooseOption(
    user,
    within(dialog).getByRole("combobox", { name: "Expires" }),
    "Custom date…"
  );
  await user.click(
    within(dialog).getByRole("button", { name: /^Expiry date/ })
  );
  return screen.findByRole("grid");
}

function dayName(date: Date): RegExp {
  return new RegExp(format(date, "MMMM do, yyyy"));
}

function dayButton(calendar: HTMLElement, date: Date): HTMLElement {
  return within(calendar).getByRole("button", { name: dayName(date) });
}
