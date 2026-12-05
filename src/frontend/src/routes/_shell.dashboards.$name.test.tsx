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
    fetchDashboardDrilldownPage: vi.fn(),
    fetchMetric: vi.fn(),
    runMetric: vi.fn(),
    sendChat: vi.fn(),
    fetchPins: vi.fn(),
    fetchFolders: vi.fn(),
    removeFromFolder: vi.fn(),
  };
});
const role = vi.hoisted(() => ({ isAdmin: true }));
vi.mock("@/queries/identity-me", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/queries/identity-me")>()),
  useIsAdmin: () => ({
    isAdmin: role.isAdmin,
    isPending: false,
    isError: false,
    retry: () => {},
  }),
}));
// WORKAROUND: Recharts draws nothing at jsdom's zero size; a line chart stands
// in as one button per point.
vi.mock("recharts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("recharts")>()),
  ResponsiveContainer: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  LineChart: ({
    data,
    onClick,
  }: {
    data: Record<string, unknown>[];
    onClick?: (state: { activeTooltipIndex: number }) => void;
  }) => (
    <div>
      {data.map((_, index) => (
        <button
          key={index}
          type="button"
          aria-label={`point ${index}`}
          onClick={() => onClick?.({ activeTooltipIndex: index })}
        />
      ))}
    </div>
  ),
}));
vi.mock("@/components/custom/frontx-board", () => ({
  default: ({ id, range }: { id: string; range?: string }) => (
    <div data-testid="frontx-board" data-id={id} data-range={range ?? ""} />
  ),
}));
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getVirtualItems: () =>
      Array.from({ length: count }, (_, index) => ({
        index,
        start: index * 44,
      })),
    getTotalSize: () => count * 44,
    measureElement: () => {},
  }),
}));

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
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
  role.isAdmin = true;
  portalRouter.reset();
  vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([]);
  vi.mocked(customClient.fetchFolders).mockResolvedValue({
    folders: [],
    unfiled: 0,
  });
});

describe("/dashboards/$name", () => {
  it("draws each widget through the dashboard's own routes", async () => {
    boardOfCommits();

    render(<Component />, { wrapper });

    expect(
      await screen.findByRole("cell", { name: "1 Sep 2026" })
    ).toBeInTheDocument();
    expect(await screen.findByRole("cell", { name: "59" })).toBeInTheDocument();
    expect(customClient.fetchDashboardWidgets).toHaveBeenCalledWith(
      "engineering"
    );
    expect(customClient.runDashboardWidget).toHaveBeenCalledWith(
      "engineering",
      "commits_table",
      undefined
    );
    expect(customClient.runMetric).not.toHaveBeenCalled();
    expect(customClient.fetchMetric).not.toHaveBeenCalled();
  });

  it("runs a compared stat once more over the previous period and shows the change", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: {
        title: "Engineering",
        widgets: ["deploys"],
        time_ranges: ["P30D"],
        default_range: "P30D",
      },
    });
    vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
      drawn(
        "deploys",
        { type: "stat", metric: "m", value: "n", compare: {} },
        CLOCK
      ),
    ]);
    vi.mocked(customClient.runDashboardWidget).mockImplementation(
      async (_board, _widget, options) => ({
        columns: ["n"],
        rows: [[options?.previous ? 100 : 125]],
      })
    );
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    expect(
      await screen.findByText("+25% since the previous period")
    ).toBeInTheDocument();
    expect(customClient.runDashboardWidget).toHaveBeenCalledWith(
      "engineering",
      "deploys",
      { range: "P30D", bucket: false }
    );
    expect(customClient.runDashboardWidget).toHaveBeenCalledWith(
      "engineering",
      "deploys",
      { range: "P30D", bucket: false, previous: true }
    );
  });

  it("opens the rows behind a widget for an administrator, through the dashboard", async () => {
    boardOfCommits();
    vi.mocked(customClient.fetchMetric).mockResolvedValue({
      name: "Commits per day",
      definition: { dataset: "commits", fields: [] },
    });
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue({
      selection: {
        metric: "commits_per_day",
        sort: { key: "day", direction: "asc" },
      },
      columns: [],
      rows: [],
      next_cursor: null,
    });

    render(<Component />, { wrapper });

    const [more] = await screen.findAllByRole("button", {
      name: "More for Widget",
    });
    await userEvent.click(more as HTMLElement);
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "Show data" })
    );

    await waitFor(() =>
      expect(customClient.fetchDashboardDrilldownPage).toHaveBeenCalledWith(
        "engineering",
        "commits_table",
        { limit: 100, cursor: undefined },
        expect.anything()
      )
    );
  });

  it("opens the rows behind a member's widget, with no way into its definitions", async () => {
    role.isAdmin = false;
    boardOfCommits({
      ownerPersonId: "01900000-0000-7000-8000-00000000000a",
      access: "viewer",
    });
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue({
      selection: {
        metric: "commits_per_day",
        sort: { key: "day", direction: "asc" },
      },
      columns: [],
      rows: [],
      next_cursor: null,
    });

    render(<Component />, { wrapper });

    expect(await screen.findByRole("cell", { name: "59" })).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Edit engineering" })
    ).toBeNull();
    const [more] = await screen.findAllByRole("button", {
      name: "More for Widget",
    });
    await userEvent.click(more as HTMLElement);
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "Show data" })
    );

    await waitFor(() =>
      expect(customClient.fetchDashboardDrilldownPage).toHaveBeenCalledWith(
        "engineering",
        "commits_table",
        { limit: 100, cursor: undefined },
        expect.anything()
      )
    );
    expect(customClient.fetchMetric).not.toHaveBeenCalled();
  });

  it("says a widget the dashboard no longer draws cannot be read", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: { title: "Engineering", widgets: ["gone"] },
    });
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    expect(
      await screen.findByText("This widget is no longer on the dashboard.")
    ).toBeInTheDocument();
    expect(customClient.runDashboardWidget).not.toHaveBeenCalled();
  });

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
      ).toHaveAttribute("href", "/dashboards?folder=f-mine");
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

  it("draws items in order, with headings and prose between the widgets, whatever size a widget asks for", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: {
        title: "Engineering",
        items: [
          { heading: "Per person" },
          { widget: "commits_table", size: "small" },
          { text: "Merge commits excluded." },
        ],
      },
    });
    vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
      drawn("commits_table", {
        type: "table",
        metric: "commits_per_day",
        columns: ["day"],
      }),
    ]);
    vi.mocked(customClient.runDashboardWidget).mockResolvedValue({
      columns: ["day"],
      rows: [["2026-09-01"]],
    });
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    expect(
      await screen.findByRole("heading", { name: "Per person" })
    ).toBeInTheDocument();
    expect(
      await screen.findByText("Merge commits excluded.")
    ).toBeInTheDocument();
    expect(
      await screen.findByRole("cell", { name: "1 Sep 2026" })
    ).toBeInTheDocument();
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

  it("says a dashboard it cannot read is not there, with no retry offered", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockRejectedValue(
      new customClient.CustomApiError(404, { title: "not found" })
    );
    portalRouter.go("/dashboards/does-not-exist");

    render(<Component />, { wrapper });

    expect(
      await screen.findByText("That dashboard is not there.")
    ).toBeInTheDocument();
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

describe("/dashboards/$name — with planned sections on", () => {
  afterEach(() => setPortalShowPlanned(false));

  it("draws the board through FrontX on the selected window and keeps the page around it", async () => {
    setPortalShowPlanned(true);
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
    expect(screen.getByRole("toolbar", { name: "Period" })).toBeInTheDocument();
  });

  it("starts each widget's run on the selected window while the FrontX board loads", async () => {
    setPortalShowPlanned(true);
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

  it("goes back to the current board when planned sections turn off", async () => {
    setPortalShowPlanned(true);
    boardOfCommits();
    render(<Component />, { wrapper });
    await screen.findByTestId("frontx-board");

    act(() => setPortalShowPlanned(false));

    expect(await screen.findByRole("cell", { name: "59" })).toBeInTheDocument();
    expect(screen.queryByTestId("frontx-board")).not.toBeInTheDocument();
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

  it("says No data, not an empty window, for an empty series on a board with no window, in the card and expanded", async () => {
    board({}, true, LINE, []);

    render(<Component />, { wrapper });

    expect(await screen.findByText("No data.")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "Expand Widget" })
    );
    const dialog = await screen.findByRole("dialog", { name: "Widget" });

    expect(await within(dialog).findByText("No data.")).toBeInTheDocument();
    expect(
      screen.queryByText("Nothing in this window. Try a wider range.")
    ).not.toBeInTheDocument();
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

  it("runs a clockless widget over everything and says so on its face", async () => {
    board({ time_ranges: ["PDC", "P30D"], default_range: "P30D" }, false);

    render(<Component />, { wrapper });

    expect(await screen.findByText("All time")).toBeInTheDocument();
    await ran(undefined);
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

describe("/dashboards/$name — widgets that cannot be read", () => {
  it("says the widgets could not be read and offers a retry", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: { title: "Engineering", widgets: ["opened_line"] },
    });
    vi.mocked(customClient.fetchDashboardWidgets).mockRejectedValue(
      new Error("down")
    );
    portalRouter.go("/dashboards/engineering");

    render(<Component />, { wrapper });

    expect(await screen.findByRole("button", { name: /retry/i })).toBeVisible();
    expect(customClient.runDashboardWidget).not.toHaveBeenCalled();
  });
});

describe("/dashboards/$name — a widget the service is too busy to run", () => {
  it("says it is busy and runs it again on retry", async () => {
    boardOfCommits();
    vi.mocked(customClient.runDashboardWidget).mockRejectedValueOnce(
      new customClient.CustomApiError(429, { detail: "busy" })
    );

    render(<Component />, { wrapper });

    const busy = await screen.findByRole("status", {
      name: "Busy, try again.",
    });
    await userEvent.click(within(busy).getByRole("button", { name: "Retry" }));

    expect(await screen.findByRole("cell", { name: "59" })).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(customClient.runDashboardWidget).toHaveBeenCalledTimes(2);
  });
});

describe("/dashboards/$name — a widget expanded over the window", () => {
  function cachedWrapper({ children }: { children: ReactNode }) {
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false, staleTime: Infinity } },
    });
    return createElement(
      QueryClientProvider,
      { client: queryClient },
      children
    );
  }

  it("expands a widget into a dialog named in the URL, on the rows and window the card already ran", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: {
        title: "Engineering",
        widgets: ["commits_table"],
        time_ranges: ["P30D"],
        default_range: "P30D",
      },
    });
    vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
      { ...COMMITS_TABLE, clock: CLOCK },
    ]);
    vi.mocked(customClient.runDashboardWidget).mockResolvedValue({
      columns: ["day", "lines"],
      rows: [["2026-09-01", 59]],
    });
    portalRouter.go("/dashboards/engineering");
    render(<Component />, { wrapper: cachedWrapper });

    expect(await screen.findByRole("cell", { name: "59" })).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "Expand Widget" })
    );

    expect(portalRouter.search.widget).toBe("commits_table");
    const dialog = await screen.findByRole("dialog", { name: "Widget" });
    expect(
      within(dialog).getByRole("cell", { name: "59" })
    ).toBeInTheDocument();
    expect(customClient.runDashboardWidget).toHaveBeenCalledTimes(1);
    expect(customClient.runDashboardWidget).toHaveBeenCalledWith(
      "engineering",
      "commits_table",
      { range: "P30D", bucket: false }
    );
  });

  it("opens on the widget the URL already names", async () => {
    boardOfCommits();
    portalRouter.set({ widget: "commits_table" });
    render(<Component />, { wrapper });

    const dialog = await screen.findByRole("dialog");
    expect(
      await within(dialog).findByRole("cell", { name: "59" })
    ).toBeInTheDocument();
  });

  it("closes in place, so Back does not reopen it, and returns focus to Expand", async () => {
    boardOfCommits();
    render(<Component />, { wrapper });

    const expand = await screen.findByRole("button", { name: "Expand Widget" });
    await userEvent.click(expand);
    await screen.findByRole("dialog");
    await userEvent.keyboard("{Escape}");

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(portalRouter.search.widget).toBeUndefined();
    expect(portalRouter.navigations.at(-1)).toMatchObject({ replace: true });
    expect(expand).toHaveFocus();
  });

  it("runs a widget again from the expanded view when the service was too busy", async () => {
    boardOfCommits();
    vi.mocked(customClient.runDashboardWidget).mockRejectedValueOnce(
      new customClient.CustomApiError(429, { detail: "busy" })
    );
    portalRouter.set({ widget: "commits_table" });
    render(<Component />, { wrapper: cachedWrapper });

    const dialog = await screen.findByRole("dialog");
    const busy = await within(dialog).findByRole("status", {
      name: "Busy, try again.",
    });
    await userEvent.click(within(busy).getByRole("button", { name: "Retry" }));

    expect(
      await within(dialog).findByRole("cell", { name: "59" })
    ).toBeInTheDocument();
    expect(customClient.runDashboardWidget).toHaveBeenCalledTimes(2);
  });

  it("opens nothing for a widget the board does not draw", async () => {
    boardOfCommits();
    portalRouter.set({ widget: "not_on_this_board" });
    render(<Component />, { wrapper });

    expect(await screen.findByRole("cell", { name: "59" })).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("offers a member the expanded view too", async () => {
    role.isAdmin = false;
    boardOfCommits({ access: "viewer" });
    render(<Component />, { wrapper });

    expect(
      await screen.findByRole("button", { name: "Expand Widget" })
    ).toBeInTheDocument();
  });

  it("never expands a stat, which is one number, even when the URL names it", async () => {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: { title: "Engineering", widgets: ["merged_stat"] },
    });
    vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
      drawn("merged_stat", {
        type: "stat",
        metric: "merged",
        value: "total",
        label: "Merged",
      }),
    ]);
    vi.mocked(customClient.runDashboardWidget).mockResolvedValue({
      columns: ["total"],
      rows: [[7]],
    });
    portalRouter.go("/dashboards/engineering");
    portalRouter.set({ widget: "merged_stat" });
    render(<Component />, { wrapper });

    expect(await screen.findByText("7")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Expand/ })).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

describe("/dashboards/$name — a click on a chart", () => {
  const COMMITS_LINE = drawn(
    "commits_line",
    { type: "line", metric: "commits_per_day", x: "bucket", y: "commits" },
    CLOCK
  );

  function boardOfLine() {
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      ...READ,
      body: {
        title: "Engineering",
        widgets: ["commits_line"],
        time_ranges: ["P30D"],
        default_range: "P30D",
      },
    });
    vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
      COMMITS_LINE,
    ]);
    vi.mocked(customClient.runDashboardWidget).mockResolvedValue({
      columns: ["bucket", "commits"],
      rows: [
        ["2026-10-01 00:00:00.000", 4],
        ["2026-10-02 00:00:00.000", 7],
      ],
    });
    vi.mocked(customClient.fetchMetric).mockResolvedValue({
      name: "Commits per day",
      definition: { dataset: "commits", fields: [] },
      clock: CLOCK,
    });
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue({
      selection: {
        metric: "commits_per_day",
        sort: { key: "day", direction: "asc" },
      },
      columns: [],
      rows: [],
      next_cursor: null,
    });
    portalRouter.go("/dashboards/engineering");
  }

  function drilledRange() {
    return vi
      .mocked(customClient.fetchDashboardDrilldownPage)
      .mock.calls.at(-1)?.[2].range;
  }

  it("opens an administrator every row the widget reads, over the board's window", async () => {
    boardOfLine();
    render(<Component />, { wrapper });

    await userEvent.click(
      await screen.findByRole("button", { name: "point 0" })
    );

    expect(
      await screen.findByRole("dialog", { name: "Widget" })
    ).toBeInTheDocument();
    await waitFor(() => expect(drilledRange()).toBe("P30D"));
  });

  it("opens the rows over the expanded view, and Escape closes only them", async () => {
    boardOfLine();
    portalRouter.set({ widget: "commits_line" });
    render(<Component />, { wrapper });

    const expanded = await screen.findByRole("dialog", { name: "Widget" });
    await userEvent.click(
      await within(expanded).findByRole("button", { name: "point 1" })
    );
    await waitFor(() => expect(drilledRange()).toBe("P30D"));

    await userEvent.keyboard("{Escape}");

    await waitFor(() =>
      expect(screen.getAllByRole("dialog", { hidden: true })).toHaveLength(1)
    );
    expect(portalRouter.search.widget).toBe("commits_line");
  });

  it("offers Show data in the expanded view, where no menu reaches it", async () => {
    boardOfLine();
    portalRouter.set({ widget: "commits_line" });
    render(<Component />, { wrapper });

    const expanded = await screen.findByRole("dialog", { name: "Widget" });
    await userEvent.click(
      within(expanded).getByRole("button", { name: "Show data" })
    );

    await waitFor(() => expect(drilledRange()).toBe("P30D"));
  });

  it("opens a member the rows from a point and from Show data in the expanded view", async () => {
    role.isAdmin = false;
    boardOfLine();
    portalRouter.set({ widget: "commits_line" });
    render(<Component />, { wrapper });

    const expanded = await screen.findByRole("dialog", { name: "Widget" });
    expect(
      within(expanded).getByRole("button", { name: "Show data" })
    ).toBeInTheDocument();
    await userEvent.click(
      await within(expanded).findByRole("button", { name: "point 0" })
    );

    await waitFor(() =>
      expect(customClient.fetchDashboardDrilldownPage).toHaveBeenCalled()
    );
  });
});
