import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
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
vi.mock("@gears-frontx/ui-kit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@gears-frontx/ui-kit")>()),
  toast: { add: toast },
}));

import {
  listConnectorInstances,
  patchConnectorInstance,
  type ConnectorInstance,
} from "@/api/connector-instances-client";
import { CONNECTORS_BASE } from "@/api/connectors-client";
import { createConnectorInstanceMocks } from "@/mocks/connector-instances";
import { toastsOf } from "@/test/toast";

import { ConnectorInstances } from ".";

let mocks = createConnectorInstanceMocks();
const server = setupServer();
beforeAll(() => server.listen({ onUnhandledRequest: "error" }));
beforeEach(() => {
  toast.mockReset();
  mocks = createConnectorInstanceMocks();
  server.use(...mocks.handlers);
});
afterEach(() => {
  server.resetHandlers();
  server.events.removeAllListeners();
});
afterAll(() => server.close());

function renderSection() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <ConnectorInstances />
    </QueryClientProvider>
  );
}

async function rowOf(name: RegExp): Promise<HTMLElement> {
  const cell = await screen.findByRole("cell", { name });
  const row = cell.closest("tr");
  if (!row) throw new Error("no row");
  return row;
}

async function openAddForm(user: UserEvent, connector: string) {
  await user.click(
    await screen.findByRole("button", { name: "Add connector" })
  );
  await user.click(
    await screen.findByRole("button", { name: new RegExp(connector) })
  );
  const form = await screen.findByRole("dialog", {
    name: `Add ${connector}`,
  });
  await user.type(within(form).getByLabelText(/^Name/), "Example Lab");
  return form;
}

describe("ConnectorInstances", () => {
  it("labels each state the same way, with the reason of a failing one", async () => {
    renderSection();

    expect(
      within(await rowOf(/GitHub\s*Example Corp/)).getByText("Checking")
    ).toBeInTheDocument();
    expect(
      within(await rowOf(/Jira\s*Example Corp/)).getByText("Working")
    ).toBeInTheDocument();
    const failing = await rowOf(/GitHub\s*Example Ops/);
    expect(within(failing).getByText("Failing")).toBeInTheDocument();
    expect(
      within(failing).getByText("GitHub refused the token.")
    ).toBeInTheDocument();
    expect(
      within(failing).getByRole("button", { name: "Fix" })
    ).toBeInTheDocument();
  });

  it("shows an operator instance with no actions", async () => {
    renderSection();

    const operator = await rowOf(/Zoom\s*main/);
    expect(
      within(operator).getByText("Your operator manages it")
    ).toBeInTheDocument();
    expect(within(operator).queryByRole("button")).not.toBeInTheDocument();
  });

  it.each([
    { catalog: "loaded", fails: false },
    { catalog: "failed", fails: true },
  ])(
    "never shows a bundled instance as a row of its own when the catalog $catalog",
    async ({ fails }) => {
      const listed = await listConnectorInstances();
      const bundled: ConnectorInstance = {
        ...listed[0]!,
        connector: "github-directory",
      };
      server.use(
        http.get(`${CONNECTORS_BASE}/connectors`, () =>
          HttpResponse.json({ instances: [...listed, bundled] })
        )
      );
      if (fails)
        server.use(
          http.get(
            `${CONNECTORS_BASE}/connector-catalog`,
            () => new HttpResponse(null, { status: 500 })
          )
        );
      renderSection();

      await rowOf(/jira/i);
      expect(
        screen.queryByRole("cell", { name: /github-directory/ })
      ).not.toBeInTheDocument();
    }
  );

  it("adds a connector from the catalog and shows it as checking", async () => {
    const user = userEvent.setup();
    renderSection();

    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    const picker = await screen.findByRole("dialog", { name: "Add connector" });
    expect(within(picker).getByText("Git")).toBeInTheDocument();
    expect(
      within(picker).getByRole("button", { name: /HubSpot/ })
    ).toBeDisabled();
    expect(
      within(picker).getAllByText("Ask your operator to add it").length
    ).toBeGreaterThan(0);
    await user.click(within(picker).getByRole("button", { name: /GitHub/ }));

    const form = await screen.findByRole("dialog", { name: "Add GitHub" });
    expect(within(form).getByLabelText(/^Name/)).toHaveFocus();
    expect(
      within(form).getByText(
        "Also brings in the people of these organizations."
      )
    ).toBeInTheDocument();
    await user.type(within(form).getByLabelText(/^Name/), "Example Lab");
    await user.type(
      within(form).getByLabelText(/GitHub Token/),
      "example-token"
    );
    await user.type(
      within(form).getByRole("combobox", { name: /Organizations/ }),
      "example-lab{Enter}"
    );
    await user.type(within(form).getByLabelText(/Start Date/), "2026-01-01");
    await user.click(within(form).getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    expect(toastsOf(toast, "success")).toEqual([
      expect.objectContaining({
        title: "Saved. Not confirmed yet.",
        description: "The connection check runs now.",
      }),
    ]);
    expect(
      within(await rowOf(/GitHub\s*Example Lab/)).getByText("Checking")
    ).toBeInTheDocument();
  });

  it("keeps the form open and marks each field the service refused", async () => {
    const user = userEvent.setup();
    renderSection();

    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    await user.click(await screen.findByRole("button", { name: /Jira/ }));
    const form = await screen.findByRole("dialog", { name: "Add Jira" });
    await user.type(within(form).getByLabelText(/^Name/), "Example Tracker");
    await user.click(within(form).getByRole("button", { name: "Save" }));

    expect(await within(form).findAllByText("Enter a value.")).toHaveLength(3);
    expect(within(form).getByLabelText(/Jira API Token/)).toHaveAttribute(
      "aria-invalid",
      "true"
    );
    expect(toast).not.toHaveBeenCalled();
  });

  it.each([
    {
      limit: "maximum",
      connector: "Zoom",
      label: /Page Size/,
      fill: (user: UserEvent, input: HTMLElement) =>
        user.type(input, "{Control>}a{/Control}301"),
      problem: "Enter a number of 300 or less.",
    },
    {
      limit: "minimum",
      connector: "Zoom",
      label: /Page Size/,
      fill: (user: UserEvent, input: HTMLElement) =>
        user.type(input, "{Control>}a{/Control}0"),
      problem: "Enter a number of 1 or more.",
    },
    {
      limit: "pattern",
      connector: "BambooHR",
      label: /BambooHR Domain/,
      fill: (user: UserEvent, input: HTMLElement) =>
        user.type(input, "-example-"),
      problem: "Enter a value in the form that the connector accepts.",
    },
    {
      limit: "max_length",
      connector: "BambooHR",
      label: /BambooHR Domain/,
      fill: async (_: UserEvent, input: HTMLElement) => {
        fireEvent.change(input, { target: { value: "a".repeat(64) } });
      },
      problem: "Enter 63 characters or fewer.",
    },
    {
      limit: "max_items",
      connector: "GitHub",
      label: /Organizations/,
      fill: (user: UserEvent, input: HTMLElement) =>
        user.type(input, "a{Enter}b{Enter}c{Enter}d{Enter}e{Enter}f{Enter}"),
      problem: "Enter 5 items or fewer.",
    },
  ])(
    "marks a value past its $limit and sends nothing",
    async ({ connector, label, fill, problem }) => {
      const user = userEvent.setup();
      const writes: string[] = [];
      server.events.on("request:start", ({ request }) => {
        if (request.method !== "GET") writes.push(request.method);
      });
      renderSection();

      const form = await openAddForm(user, connector);
      const input = within(form).getByLabelText(label);
      await fill(user, input);
      await user.click(within(form).getByRole("button", { name: "Save" }));

      expect(await within(form).findByText(problem)).toBeInTheDocument();
      expect(input).toHaveAttribute("aria-invalid", "true");
      expect(writes).toEqual([]);
    }
  );

  it("saves values at the edge of their limits", async () => {
    const user = userEvent.setup();
    renderSection();

    const form = await openAddForm(user, "Zoom");
    await user.type(
      within(form).getByLabelText(/Zoom Account ID/),
      "example-account"
    );
    await user.type(
      within(form).getByLabelText(/Zoom Client ID/),
      "example-client"
    );
    await user.type(
      within(form).getByLabelText(/Zoom Client Secret/),
      "example-secret"
    );
    await user.type(
      within(form).getByLabelText(/Page Size/),
      "{Control>}a{/Control}300"
    );
    await user.click(within(form).getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    expect(toastsOf(toast, "success")).toHaveLength(1);
  });

  it("marks the field the service refused when the form let its value through", async () => {
    const user = userEvent.setup();
    renderSection();

    const form = await openAddForm(user, "Jira");
    await user.type(
      within(form).getByLabelText(/Jira Instance URL/),
      "https://tracker.example.com"
    );
    await user.type(
      within(form).getByLabelText(/Jira Email/),
      "admin@example.com"
    );
    await user.type(
      within(form).getByLabelText(/Jira API Token/),
      "example-token"
    );
    const override = within(form).getByLabelText(/Story Points Field ID/);
    await user.type(override, "[[1]");
    await user.click(within(form).getByRole("button", { name: "Save" }));

    expect(
      await within(form).findByText(
        "Enter text that is not a JSON list or object."
      )
    ).toBeInTheDocument();
    expect(override).toHaveAttribute("aria-invalid", "true");
    expect(within(form).getByLabelText(/Jira Email/)).not.toHaveAttribute(
      "aria-invalid"
    );
  });

  it("shows the service reason for a conflict", async () => {
    const user = userEvent.setup();
    renderSection();

    await user.click(
      await screen.findByRole("button", { name: "Add connector" })
    );
    await user.click(await screen.findByRole("button", { name: /Jira/ }));
    const form = await screen.findByRole("dialog", { name: "Add Jira" });
    await user.type(within(form).getByLabelText(/^Name/), "Example Corp");
    await user.type(
      within(form).getByLabelText(/Jira Instance URL/),
      "https://tracker.example.com"
    );
    await user.type(
      within(form).getByLabelText(/Jira Email/),
      "admin@example.com"
    );
    await user.type(
      within(form).getByLabelText(/Jira API Token/),
      "example-token"
    );
    await user.click(within(form).getByRole("button", { name: "Save" }));

    expect(
      await within(form).findByText("The name Example Corp is in use.")
    ).toBeInTheDocument();
  });

  it("edits with the same form, shows a set secret, and saves a change", async () => {
    const user = userEvent.setup();
    renderSection();

    await user.click(
      within(await rowOf(/Jira\s*Example Corp/)).getByRole("button", {
        name: "Edit",
      })
    );
    const form = await screen.findByRole("dialog", {
      name: "Jira · Example Corp",
    });
    expect(within(form).getByText("Set")).toBeInTheDocument();
    expect(
      within(form).getByRole("button", { name: "Replace" })
    ).toBeInTheDocument();
    const email = within(form).getByLabelText(/Jira Email/);
    await user.clear(email);
    await user.type(email, "ops@example.com");
    await user.click(within(form).getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    expect(toastsOf(toast, "success")).toHaveLength(1);
    expect(
      within(await rowOf(/Jira\s*Example Corp/)).getByText("Checking")
    ).toBeInTheDocument();
  });

  it("stays open while a save runs and then reports how it ended", async () => {
    const user = userEvent.setup();
    let release = () => {};
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    server.use(
      http.patch(`${CONNECTORS_BASE}/connectors/*`, async () => {
        await held;
      })
    );
    renderSection();

    await user.click(
      within(await rowOf(/Jira\s*Example Corp/)).getByRole("button", {
        name: "Edit",
      })
    );
    const form = await screen.findByRole("dialog", {
      name: "Jira · Example Corp",
    });
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await user.keyboard("{Escape}");

    expect(form).toBeInTheDocument();
    release();
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    expect(toastsOf(toast, "success")).toHaveLength(1);
  });

  it("says so when someone else changed the connector first", async () => {
    const user = userEvent.setup();
    renderSection();

    await user.click(
      within(await rowOf(/Jira\s*Example Corp/)).getByRole("button", {
        name: "Edit",
      })
    );
    const form = await screen.findByRole("dialog", {
      name: "Jira · Example Corp",
    });
    const jira = (await listConnectorInstances()).find(
      (i) => i.connector === "jira"
    );
    if (!jira) throw new Error("no jira");
    await patchConnectorInstance(jira, { display_name: "Example Corp" });
    await user.click(within(form).getByRole("button", { name: "Save" }));

    expect(
      await within(form).findByText(
        "Someone changed this connector after you opened it. Close it and open it again."
      )
    ).toBeInTheDocument();
  });

  it("removes a connector after a confirmation that keeps the data", async () => {
    const user = userEvent.setup();
    renderSection();

    await user.click(
      within(await rowOf(/Jira\s*Example Corp/)).getByRole("button", {
        name: "Remove",
      })
    );
    const confirm = await screen.findByRole("dialog", {
      name: "Remove Jira · Example Corp?",
    });
    expect(
      within(confirm).getByText("Syncs stop. The data already loaded stays.")
    ).toBeInTheDocument();
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));

    await waitFor(() =>
      expect(
        screen.queryByRole("cell", { name: /Jira/ })
      ).not.toBeInTheDocument()
    );
  });
});
