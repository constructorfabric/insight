vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return {
    ...portalRouterMock(),
    createFileRoute: () => (options: Record<string, unknown>) => options,
  };
});
vi.mock("@/api/custom-client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api/custom-client")>();
  return {
    ...actual,
    fetchDashboardRead: vi.fn(),
    fetchDashboardWidgets: vi.fn(),
    runDashboardWidget: vi.fn(),
    sendChat: vi.fn(),
    fetchPins: vi.fn(),
    fetchFolders: vi.fn(),
    removeFromFolder: vi.fn(),
  };
});
vi.mock("@/queries/identity-me", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/queries/identity-me")>()),
  useIsAdmin: () => ({
    isAdmin: true,
    isPending: false,
    isError: false,
    retry: () => {},
  }),
}));
vi.mock("@/components/custom/frontx-board", () => ({
  default: ({ id, range }: { id: string; range?: string }) => (
    <div data-testid="frontx-board" data-id={id} data-range={range ?? ""} />
  ),
}));

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import * as customClient from "@/api/custom-client";
import type { DashboardWidget, Widget } from "@/api/custom-client";
import { setPortalShowPlanned } from "@/lib/portal/portal-store";
import { portalRouter } from "@/test/portal-router";

import { Route } from "./_shell.dashboards.$name";

const READ = {
  name: "engineering",
  tags: [],
  ownerPersonId: null,
  ownerName: null,
  visibility: null,
  access: "ownerless" as const,
  folders: [],
  carries: true,
};

const CLOCK = { field: "occurred_at", from: "dataset" as const };

const Component = (Route as unknown as { component: () => React.ReactNode })
  .component;

function wrapper({ children }: { children: ReactNode }) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return createElement(QueryClientProvider, { client: queryClient }, children);
}

function drawn(
  id: string,
  body: Widget,
  clock: DashboardWidget["clock"] = null
): DashboardWidget {
  return { id, name: "Widget", body, clock };
}

const COMMITS_TABLE = drawn("commits_table", {
  type: "table",
  metric: "commits_per_day",
  columns: ["day", "lines"],
});

function boardOfCommits(extra: Partial<typeof READ> | object = {}) {
  vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
    ...READ,
    body: { title: "Engineering", widgets: ["commits_table"] },
    ...extra,
  });
  vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
    COMMITS_TABLE,
  ]);
  vi.mocked(customClient.runDashboardWidget).mockResolvedValue({
    columns: ["day", "lines"],
    rows: [["2026-09-01", 59]],
  });
  portalRouter.go("/dashboards/engineering");
}

beforeEach(() => {
  vi.resetAllMocks();
  portalRouter.reset();
  vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([]);
  vi.mocked(customClient.fetchFolders).mockResolvedValue({
    folders: [],
    unfiled: 0,
  });
});

describe("/dashboards/$name", () => {
  it.each([
    ["one folder", [{ id: "f-mine", name: "Mine" }], "in Mine"],
    [
      "two folders",
      [
        { id: "f-mine", name: "Mine" },
        { id: "f-viewed", name: "Viewed" },
      ],
      "in Mine +1 and Viewed",
    ],
  ] as const)(
    "says in its byline which folder holds it, for %s",
    async (_case, folders, line) => {
      vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
        ...READ,
        body: { title: "Engineering", widgets: [] },
        folders: [...folders],
      });
      portalRouter.go("/dashboards/engineering");

      render(<Component />, { wrapper });

      expect(
        await screen.findByRole("link", { name: "Mine" }),
        `case: ${_case}`
      ).toHaveAttribute("href", "/dashboards/folders/f-mine");
      expect(screen.getByText(/^in/).textContent).toBe(line);
    }
  );

  it("names no folder for a dashboard filed nowhere", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: { title: "Engineering", widgets: [] },
      folders: [],
    });
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    await screen.findByRole("heading", { name: "Engineering" });
    expect(screen.queryByText(/^in /)).toBeNull();
  });

  it("offers Edit and the ··· menu in the header", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: { title: "Engineering", widgets: [] },
    });
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    const header = (
      await screen.findByRole("heading", { level: 1, name: "Engineering" })
    ).closest("header") as HTMLElement;
    expect(
      within(header).getByRole("button", { name: "Edit engineering" })
    ).toHaveAttribute("href", "/dashboards/edit/dashboards/engineering");
    expect(
      within(header).getByRole("button", { name: "More for engineering" })
    ).toBeInTheDocument();
  });

  it("names the owner the read names, and offers a viewer neither Edit nor Share", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: { title: "Engineering", widgets: [] },
      ownerPersonId: "01900000-0000-7000-8000-00000000000a",
      ownerName: "Jane Doe",
      visibility: null,
      access: "viewer",
    });
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    const header = (
      await screen.findByRole("heading", { level: 1, name: "Engineering" })
    ).closest("header") as HTMLElement;
    expect(within(header).getByText("Jane Doe")).toBeInTheDocument();
    expect(within(header).queryByText(/Owner:/)).toBeNull();
    expect(
      within(header).queryByRole("button", { name: "Edit engineering" })
    ).toBeNull();
    expect(
      within(header).queryByRole("button", { name: "Share engineering" })
    ).toBeNull();
    expect(
      within(header).getByRole("button", { name: "More for engineering" })
    ).toBeInTheDocument();
  });

  it("reads the dashboard by the id in the path and heads it by name when it has no title", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      name: "Platform board",
      body: { title: "", widgets: [] },
    });
    portalRouter.go("/dashboards/0190aaaa-0000-7000-8000-000000000001");

    render(<Component />, { wrapper });

    expect(
      await screen.findByRole("heading", { level: 1, name: "Platform board" })
    ).toBeInTheDocument();
    expect(customClient.fetchDashboardRead).toHaveBeenCalledWith(
      "0190aaaa-0000-7000-8000-000000000001"
    );
  });

  it("shows a loading state before the dashboard resolves", () => {
    vi.mocked(customClient.fetchDashboardRead).mockReturnValue(
      new Promise(() => {})
    );
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    expect(
      screen.getByRole("status", { name: /loading/i })
    ).toBeInTheDocument();
  });

  it("shows the no-access page when a dashboard is missing, with no retry offered", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockRejectedValue(
      new customClient.CustomApiError(404, { title: "not found" })
    );
    portalRouter.go("/dashboards/does-not-exist");

    render(<Component />, { wrapper });

    expect(
      await screen.findByText("You cannot open this page.")
    ).toBeInTheDocument();
    expect(
      screen.queryByText("That dashboard is not there.")
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /retry/i })
    ).not.toBeInTheDocument();
  });

  it("shows a retryable error state when the dashboard fails to load for another reason", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockRejectedValue(
      new Error("network down")
    );
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    expect(
      await screen.findByRole("button", { name: /retry/i })
    ).toBeInTheDocument();
  });
});

describe("/dashboards/$name — the FrontX board", () => {
  afterEach(() => setPortalShowPlanned(false));

  it.each([
    ["off", false],
    ["on", true],
  ] as const)(
    "draws the board through FrontX with planned sections %s, on the selected window, and keeps the page around it",
    async (_case, planned) => {
      setPortalShowPlanned(planned);
      boardOfCommits({
        body: {
          title: "Engineering",
          widgets: ["commits_table"],
          time_ranges: ["P7D", "P30D"],
          default_range: "P30D",
        },
      });

      render(<Component />, { wrapper });

      const board = await screen.findByTestId("frontx-board");
      expect(board).toHaveAttribute("data-id", "engineering");
      expect(board).toHaveAttribute("data-range", "P30D");
      expect(
        screen.getByRole("heading", { name: "Engineering" })
      ).toBeInTheDocument();
      expect(
        screen.getByRole("toolbar", { name: "Period" })
      ).toBeInTheDocument();
    }
  );

  it("starts each widget's run on the selected window while the FrontX board loads", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: {
        title: "Engineering",
        widgets: ["opened_line", "commits_table"],
        time_ranges: ["P7D", "P30D"],
        default_range: "P30D",
      },
    });
    vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
      drawn(
        "opened_line",
        { type: "line", metric: "opened", x: "bucket", y: "total" },
        CLOCK
      ),
      COMMITS_TABLE,
    ]);
    vi.mocked(customClient.runDashboardWidget).mockResolvedValue({
      columns: ["day", "lines"],
      rows: [],
    });
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    await vi.waitFor(() =>
      expect(vi.mocked(customClient.runDashboardWidget).mock.calls).toEqual([
        ["engineering", "opened_line", { range: "P30D", bucket: true }],
        ["engineering", "commits_table", undefined],
      ])
    );
  });
});

describe("/dashboards/$name — the window it is read over", () => {
  const LINE: Widget = {
    type: "line",
    metric: "opened",
    x: "bucket",
    y: "total",
  };

  const BAR: Widget = {
    type: "bar",
    metric: "opened",
    x: "team",
    y: "total",
  };

  function board(
    extra: Record<string, unknown>,
    clocked = true,
    body: Widget = LINE,
    rows: unknown[][] = [["2026-09-01", 2]]
  ) {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: { title: "Engineering", widgets: ["opened_line"], ...extra },
    });
    vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
      drawn("opened_line", body, clocked ? CLOCK : null),
    ]);
    vi.mocked(customClient.runDashboardWidget).mockResolvedValue({
      columns: ["bucket", "team", "total"],
      rows: rows.map(([bucket, total]) => [bucket, "platform", total]),
    });
    portalRouter.go("/dashboards/engineering");
  }

  const ran = (options: unknown) =>
    vi.waitFor(() => {
      expect(customClient.runDashboardWidget).toHaveBeenCalledWith(
        "engineering",
        "opened_line",
        options
      );
    });

  it("shows no picker when the board offers none", async () => {
    board({});

    render(<Component />, { wrapper });

    expect(
      await screen.findByRole("heading", { level: 1, name: "Engineering" })
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Last 30 days" })
    ).not.toBeInTheDocument();
  });

  it.each<[string, Widget, boolean, Record<string, unknown>, unknown]>([
    [
      "a line over buckets with a clock on a board with no window over all time",
      LINE,
      true,
      {},
      { range: "inf", bucket: true },
    ],
    [
      "a bar over teams on a board with no window with no range",
      BAR,
      true,
      {},
      undefined,
    ],
    [
      "a line over buckets with no clock on a board with no window with no range",
      LINE,
      false,
      {},
      undefined,
    ],
    [
      "a line over buckets on a board with a window over that window",
      LINE,
      true,
      { time_ranges: ["P30D"], default_range: "P30D" },
      { range: "P30D", bucket: true },
    ],
  ])("runs %s", async (_, body, clocked, extra, options) => {
    board(extra, clocked, body);

    render(<Component />, { wrapper });

    await ran(options);
    for (const [, , sent] of vi.mocked(customClient.runDashboardWidget).mock
      .calls) {
      expect(sent).toEqual(options);
    }
  });

  it("opens on the board's default and asks the server for it", async () => {
    board({ time_ranges: ["PDC", "P30D"], default_range: "P30D" });

    render(<Component />, { wrapper });

    expect(
      await screen.findByRole("button", { name: "Last 30 days" })
    ).toHaveAttribute("aria-pressed", "true");
    await ran({ range: "P30D", bucket: true });
  });

  it("keeps the window picker pinned to the top while the board scrolls", async () => {
    board({ time_ranges: ["PDC", "P30D"], default_range: "P30D" });

    render(<Component />, { wrapper });

    const picker = await screen.findByRole("button", { name: "Last 30 days" });
    expect(picker.closest('[role="toolbar"]')).toHaveClass("sticky");
  });

  it("puts the reader's choice in the URL", async () => {
    board({ time_ranges: ["PDC", "P30D"], default_range: "P30D" });
    render(<Component />, { wrapper });

    await userEvent.click(
      await screen.findByRole("button", { name: "Yesterday" })
    );

    expect(portalRouter.search.range).toBe("PDC");
  });

  it("opens on the window the URL already names", async () => {
    board({ time_ranges: ["PDC", "P30D"], default_range: "P30D" });
    portalRouter.set({ range: "PDC" });

    render(<Component />, { wrapper });

    await ran({ range: "PDC", bucket: true });
  });

  it("asks for a stat as one number over the whole window", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: {
        title: "Engineering",
        widgets: ["merged_stat"],
        time_ranges: ["P30D"],
        default_range: "P30D",
      },
    });
    vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
      drawn(
        "merged_stat",
        { type: "stat", metric: "merged", value: "total", label: "Merged" },
        CLOCK
      ),
    ]);
    vi.mocked(customClient.runDashboardWidget).mockResolvedValue({
      columns: ["total"],
      rows: [[7]],
    });
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    await vi.waitFor(() => {
      expect(customClient.runDashboardWidget).toHaveBeenCalledWith(
        "engineering",
        "merged_stat",
        { range: "P30D", bucket: false }
      );
    });
  });
});
