vi.mock("@/api/custom-client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api/custom-client")>();
  return {
    ...actual,
    fetchMetric: vi.fn(),
    fetchWidget: vi.fn(),
    fetchDashboardWidgets: vi.fn(),
    fetchDashboardDrilldownPage: vi.fn(),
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
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getVirtualItems: () =>
      Array.from({ length: count }, (_, index) => ({
        index,
        start: index * 44,
      })),
    getTotalSize: () => count * 44,
    measureElement: vi.fn(),
  }),
}));

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import * as customClient from "@/api/custom-client";
import {
  CustomApiError,
  type DashboardWidget,
  type DrilldownPage,
  type DrilldownPoint,
  type Widget,
} from "@/api/custom-client";

import { WidgetDrilldown, type ClickedMark } from "./widget-drilldown";

function wrapper({ children }: { children: ReactNode }) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return createElement(QueryClientProvider, { client: queryClient }, children);
}

const CLOCK = { field: "merged_at", from: "metric" as const };

const CLOCKLESS = {
  name: "Pull requests",
  definition: {
    dataset: "pull_requests",
    fields: [{ field: "id", type: "int", agg: "count", as_name: "total" }],
  },
};

const COLUMNS: DrilldownPage["columns"] = [
  { key: "service", label: "service", type: "string", sortable: true, percent: false, exact: false },
  { key: "commits", label: "commits", type: "number", sortable: true, percent: false, exact: false },
];

function page(
  rows: Record<string, unknown>[],
  overrides: Partial<DrilldownPage> = {}
): DrilldownPage {
  return {
    selection: { metric: "m", sort: { key: "service", direction: "asc" } },
    columns: COLUMNS,
    rows: rows.map((values) => ({ values })),
    next_cursor: null,
    ...overrides,
  };
}

const A_WIDGET: Widget = { type: "table", metric: "m", columns: ["service"] };

function renderDrilldown(
  widget: Widget = A_WIDGET,
  options?: { range: string; bucket: boolean }
) {
  return render(
    <WidgetDrilldown
      dashboard="board"
      widgetId="w1"
      widget={widget}
      name="services"
      label="Service health"
      open
      onOpenChange={vi.fn()}
      options={options}
    />,
    { wrapper }
  );
}

function listed(drawn: Partial<DashboardWidget> = {}) {
  vi.mocked(customClient.fetchDashboardWidgets).mockResolvedValue([
    { id: "w1", name: "services", body: A_WIDGET, ...drawn },
  ]);
}

function deferred<T>() {
  let resolve: (value: T) => void = () => {};
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });
  return { promise, resolve };
}

beforeEach(() => {
  vi.resetAllMocks();
  role.isAdmin = true;
  listed();
  vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
});

describe("<WidgetDrilldown>", () => {
  it("names each column by its field label, as a chart does without one, and writes money with its currency", async () => {
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([{ merged_at: "2026-11-03", spend: 7.228, over: 2 }], {
        selection: { metric: "m", sort: { key: "merged_at", direction: "asc" } },
        columns: [
          { key: "merged_at", label: "merged_at", type: "date", sortable: true, percent: false, exact: false },
          { key: "spend", label: "Extra-usage spend", type: "number", sortable: true, percent: false, exact: false, currency: "USD" },
          { key: "over", label: "Over the limit", type: "number", sortable: true, percent: false, exact: false },
        ],
      })
    );

    renderDrilldown();

    expect(await screen.findByText("$7.23")).toBeInTheDocument();
    const headers = screen
      .getAllByRole("columnheader")
      .map((header) => header.textContent);
    expect(headers).toEqual(
      expect.arrayContaining([
        expect.stringContaining("Merged at"),
        expect.stringContaining("Extra-usage spend"),
        expect.stringContaining("Over the limit"),
      ])
    );
  });

  it("shows the column of the first sort second, and keeps it there when the reader sorts by another one", async () => {
    const user = userEvent.setup();
    const columns: DrilldownPage["columns"] = [
      ...COLUMNS,
      { key: "repo", label: "repo", type: "string", sortable: true, percent: false, exact: false },
      { key: "hours", label: "hours", type: "number", sortable: true, percent: false, exact: false },
    ];
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockImplementation(
      (_board, _widget, request) =>
        Promise.resolve(
          page([{ service: "example-api", commits: 96, repo: "api", hours: 5 }], {
            columns,
            selection: {
              metric: "m",
              sort: request?.sort ?? { key: "hours", direction: "desc" },
            },
          })
        )
    );
    const order = () =>
      screen
        .getAllByRole("columnheader")
        .map((header) => header.textContent ?? "")
        .map((text) => text.replace(/[^A-Za-z]/g, ""))
        .filter((text) => text !== "" && text !== "Expandrecord");

    renderDrilldown();
    await screen.findByText("example-api");

    expect(order()).toEqual(["Service", "Hours", "Commits", "Repo"]);
    await user.click(screen.getByRole("button", { name: /Repo/ }));
    await waitFor(() =>
      expect(customClient.fetchDashboardDrilldownPage).toHaveBeenLastCalledWith(
        "board",
        "w1",
        expect.objectContaining({ sort: { key: "repo", direction: "asc" } }),
        expect.anything()
      )
    );
    expect(order()).toEqual(["Service", "Hours", "Commits", "Repo"]);
  });

  it("reads the window the card read, so the two cannot disagree", async () => {
    listed({ clock: CLOCK });
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(page([]));

    renderDrilldown(
      { type: "stat", metric: "merged", value: "merged", label: "Merged" },
      { range: "P30D", bucket: false }
    );

    await waitFor(() => {
      expect(customClient.fetchDashboardDrilldownPage).toHaveBeenCalledWith(
        "board",
        "w1",
        { range: "P30D", bucket: false, limit: 100, cursor: undefined },
        expect.anything()
      );
    }, { timeout: 5000 });
  });

  it("does not window a metric that carries no clock of its own", async () => {
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(page([]));

    renderDrilldown(
      { type: "stat", metric: "total", value: "total", label: "Total" },
      { range: "P30D", bucket: false }
    );

    await waitFor(() => {
      expect(customClient.fetchDashboardDrilldownPage).toHaveBeenCalledWith(
        "board",
        "w1",
        { limit: 100, cursor: undefined },
        expect.anything()
      );
    }, { timeout: 5000 });
  });

  it.each([
    ["the metric it draws", {}, { clock: CLOCK }, true],
    ["its detail metric", { detail: "d" }, { clock: CLOCK }, false],
    [
      "its detail metric",
      { detail: "d" },
      { clock: CLOCK, detail_windowed: true },
      true,
    ],
  ])("windows the rows by the clock of %s", async (_metric, detail, clocks, windowed) => {
    listed(clocks);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(page([]));

    renderDrilldown(
      { type: "table", metric: "m", columns: ["service"], ...detail },
      { range: "P30D", bucket: false }
    );

    await waitFor(() => {
      expect(customClient.fetchDashboardDrilldownPage).toHaveBeenCalledWith(
        "board",
        "w1",
        {
          ...(windowed ? { range: "P30D", bucket: false } : {}),
          limit: 100,
          cursor: undefined,
        },
        expect.anything()
      );
    }, { timeout: 5000 });
  });

  it("offers an admin the drawn metric and each metric of a detail list", async () => {
    const names: Record<string, string> = {
      m: "Deploys per day",
      app: "App deploys",
      api: "API deploys",
    };
    vi.mocked(customClient.fetchMetric).mockImplementation(async (id) => ({
      ...CLOCKLESS,
      name: names[id] ?? id,
    }));
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([{ service: "example-api", commits: 96 }])
    );

    renderDrilldown({
      type: "table",
      metric: "m",
      columns: ["service"],
      detail: ["app", "api"],
    });

    for (const name of Object.values(names)) {
      expect(await screen.findByRole("button", { name })).toBeInTheDocument();
    }
    expect(screen.getByText("Metrics")).toBeInTheDocument();
  });

  it("draws the rows for a viewer who is not an admin, with no way into the stored definitions", async () => {
    role.isAdmin = false;
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([{ service: "example-api", commits: 96 }])
    );

    renderDrilldown();

    expect(await screen.findByText("example-api")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "services" })).toBeNull();
    expect(screen.queryByText("Metric")).toBeNull();
    expect(customClient.fetchMetric).not.toHaveBeenCalled();
  });

  it("draws the page the service ordered, headers announcing that order", async () => {
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([
        { service: "example-api", commits: 96 },
        { service: "example-web", commits: 128 },
      ])
    );

    renderDrilldown();

    expect(await screen.findByText("example-api")).toBeInTheDocument();
    expect(screen.getByText("example-web")).toBeInTheDocument();
    expect(
      screen.getByRole("columnheader", { name: /Service/ })
    ).toHaveAttribute("aria-sort", "ascending");
    expect(
      screen.getByRole("columnheader", { name: /Commits/ })
    ).toHaveAttribute("aria-sort", "none");
  });

  it("rounds a fraction and a percent to two decimals and keeps whole numbers as the record holds them", async () => {
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([{ service: "example-api", commits: 1234567, cost: 12.3456, share: 83.91167 }], {
        columns: [
          ...COLUMNS,
          { key: "cost", label: "cost", type: "number", sortable: true, percent: false, exact: false },
          { key: "share", label: "share", type: "number", sortable: true, percent: true, exact: false },
        ],
      })
    );

    renderDrilldown();

    expect(await screen.findByText("1234567")).toBeInTheDocument();
    expect(screen.getByText("12.35")).toBeInTheDocument();
    expect(screen.getByText("83.91%")).toBeInTheDocument();
  });

  it("asks the service for the order a header click chooses, over the same window", async () => {
    const user = userEvent.setup();
    listed({ clock: CLOCK });
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([{ service: "example-api", commits: 96 }])
    );

    renderDrilldown(
      { type: "table", metric: "merged", columns: ["service"] },
      { range: "P30D", bucket: false }
    );
    await screen.findByText("example-api");

    await user.click(screen.getByRole("button", { name: /Commits/ }));

    await waitFor(() => {
      expect(customClient.fetchDashboardDrilldownPage).toHaveBeenLastCalledWith(
        "board",
        "w1",
        {
          range: "P30D",
          bucket: false,
          sort: { key: "commits", direction: "asc" },
          limit: 100,
          cursor: undefined,
        },
        expect.anything()
      );
    }, { timeout: 5000 });
  });

  it("flips the column the service chose on the first click", async () => {
    const user = userEvent.setup();
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([{ service: "example-api", commits: 96 }])
    );

    renderDrilldown();
    await screen.findByText("example-api");

    const header = screen.getByRole("columnheader", { name: /Service/ });
    await user.click(within(header).getByRole("button"));

    await waitFor(() => {
      expect(customClient.fetchDashboardDrilldownPage).toHaveBeenLastCalledWith(
        "board",
        "w1",
        { sort: { key: "service", direction: "desc" }, limit: 100, cursor: undefined },
        expect.anything()
      );
    }, { timeout: 5000 });
  });

  it("keeps the rows on screen while a new order is on its way, then follows the answer", async () => {
    const user = userEvent.setup();
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    const reordered = deferred<DrilldownPage>();
    vi.mocked(customClient.fetchDashboardDrilldownPage)
      .mockResolvedValueOnce(page([{ service: "example-api", commits: 96 }]))
      .mockReturnValueOnce(reordered.promise);

    renderDrilldown();
    await screen.findByText("example-api");

    await user.click(screen.getByRole("button", { name: /Commits/ }));

    expect(screen.getByText("example-api")).toBeInTheDocument();
    expect(
      screen.getByRole("columnheader", { name: /Service/ })
    ).toHaveAttribute("aria-sort", "ascending");

    reordered.resolve(
      page([{ service: "example-cli", commits: 7 }], {
        selection: { metric: "m", sort: { key: "commits", direction: "asc" } },
      })
    );

    expect(await screen.findByText("example-cli")).toBeInTheDocument();
    expect(
      screen.getByRole("columnheader", { name: /Commits/ })
    ).toHaveAttribute("aria-sort", "ascending");
  });

  it("asks for the next page with the cursor the last one handed back", async () => {
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage)
      .mockResolvedValueOnce(
        page([{ service: "example-api", commits: 96 }], { next_cursor: "c1" })
      )
      .mockResolvedValue(page([{ service: "example-cli", commits: 7 }]));

    renderDrilldown();

    expect(await screen.findByText("example-cli")).toBeInTheDocument();
    expect(customClient.fetchDashboardDrilldownPage).toHaveBeenLastCalledWith(
      "board",
      "w1",
      { limit: 100, cursor: "c1" },
      expect.anything()
    );
  });

  it("says what went wrong and offers to try again", async () => {
    const user = userEvent.setup();
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage)
      .mockRejectedValueOnce(new CustomApiError(504, { detail: "metric query timed out" }))
      .mockResolvedValue(page([{ service: "example-api", commits: 96 }]));

    renderDrilldown();

    expect(await screen.findByRole("alert")).toHaveTextContent("metric query timed out");

    await user.click(screen.getByRole("button", { name: "Retry" }));

    expect(await screen.findByText("example-api")).toBeInTheDocument();
  });

  it("numbers the rows behind a widget, as the card does", async () => {
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([
        { service: "example-api", commits: 96 },
        { service: "example-web", commits: 128 },
      ])
    );

    renderDrilldown();
    await screen.findByText("example-api");

    const [header, ...body] = screen.getAllByRole("row");
    const [numberHeader] = within(header!).getAllByRole("columnheader");

    expect(numberHeader).toHaveTextContent("#");
    expect(
      body.map((row) => within(row).getAllByRole("cell")[0]!.textContent)
    ).toEqual(["1", "2"]);
  });

  it("links a cell that is a URL, so a row can be followed", async () => {
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([{ service: "https://example.com/repo/app", commits: 1 }])
    );

    renderDrilldown();

    const link = await screen.findByRole("link", {
      name: "https://example.com/repo/app",
    });
    expect(link).toHaveAttribute("href", "https://example.com/repo/app");
  });

  it("links a row to its record through its first text cell, and leaves a row without one plain", async () => {
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([], {
        rows: [
          {
            values: { service: "example-api", commits: 7 },
            link: "https://git.example.com/group/app/pull/7",
          },
          { values: { service: "example-web", commits: 8 } },
        ],
      })
    );

    renderDrilldown();

    const link = await screen.findByRole("link", { name: "example-api" });
    expect(link).toHaveAttribute(
      "href",
      "https://git.example.com/group/app/pull/7"
    );
    expect(screen.getByText("example-web").closest("a")).toBeNull();
    expect(screen.getAllByRole("link")).toHaveLength(1);
  });

  it("says there is no data rather than drawing an empty table", async () => {
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(page([]));

    renderDrilldown();

    expect(await screen.findByText("No data.")).toBeInTheDocument();
  });

  it("names the metric behind the rows and opens it by its id", async () => {
    const user = userEvent.setup();
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(page([]));

    renderDrilldown({ type: "table", metric: "m-1", columns: ["service"] });

    await user.click(
      await screen.findByRole("button", { name: "Pull requests" })
    );

    expect(
      await screen.findByText("The metric, as it is stored.")
    ).toBeInTheDocument();
    expect(customClient.fetchMetric).toHaveBeenCalledWith("m-1");
    expect(customClient.fetchMetric).not.toHaveBeenCalledWith(
      "Pull requests"
    );
  });

  it("fills the window when asked, and gives the room back", async () => {
    const user = userEvent.setup();
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([{ service: "example-api", commits: 96 }])
    );

    renderDrilldown();

    const dialog = await screen.findByRole("dialog");
    const width = () => dialog.className;

    expect(width()).toContain("80rem");

    await user.click(screen.getByRole("button", { name: "Fill the window" }));

    expect(width()).toContain("98vw");
    expect(width()).not.toContain("80rem");

    await user.click(
      screen.getByRole("button", { name: "Shrink the dialog back" })
    );

    expect(width()).toContain("80rem");
  });
});

describe("<WidgetDrilldown> for a picked mark", () => {
  const POINT = { x: "example-api" };
  const A_BAR: Widget = {
    type: "bar",
    metric: "m",
    x: "service",
    y: "commits",
    series: "team",
  };

  function renderMark(mark: ClickedMark) {
    return render(
      <WidgetDrilldown
        dashboard="board"
        widgetId="w1"
        widget={A_BAR}
        name="services"
        label="Service health"
        open
        onOpenChange={vi.fn()}
        mark={mark}
      />,
      { wrapper }
    );
  }

  function renderPoint(point: DrilldownPoint = POINT) {
    return renderMark({ kind: "point", point });
  }

  function narrowedPage(
    rows: Record<string, unknown>[],
    point: DrilldownPoint = POINT,
    overrides: Partial<DrilldownPage> = {}
  ): DrilldownPage {
    return page(rows, {
      selection: {
        metric: "m",
        sort: { key: "service", direction: "asc" },
        point,
      },
      ...overrides,
    });
  }

  it("asks the service for the rows behind the mark and names the mark it narrowed to", async () => {
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      narrowedPage([{ service: "example-api", commits: 96 }])
    );

    renderPoint();

    expect(
      await screen.findByText("Rows where Service is example-api")
    ).toBeInTheDocument();
    expect(screen.getByText("96")).toBeInTheDocument();
    expect(customClient.fetchDashboardDrilldownPage).toHaveBeenCalledWith(
      "board",
      "w1",
      { point: POINT, limit: 100, cursor: undefined },
      expect.anything()
    );
  });

  it("asks again without the mark from Show all rows", async () => {
    const user = userEvent.setup();
    vi.mocked(customClient.fetchDashboardDrilldownPage)
      .mockResolvedValueOnce(
        narrowedPage([{ service: "example-api", commits: 96 }])
      )
      .mockResolvedValue(
        page([
          { service: "example-api", commits: 96 },
          { service: "example-web", commits: 128 },
        ])
      );

    renderPoint();
    await screen.findByText("Rows where Service is example-api");

    await user.click(screen.getByRole("button", { name: "Show all rows" }));

    expect(await screen.findByText("example-web")).toBeInTheDocument();
    expect(
      screen.queryByText("Rows where Service is example-api")
    ).not.toBeInTheDocument();
    expect(customClient.fetchDashboardDrilldownPage).toHaveBeenLastCalledWith(
      "board",
      "w1",
      { limit: 100, cursor: undefined },
      expect.anything()
    );
  });

  it("names a column of the mark by the field label of the widget's metric", async () => {
    listed({ labels: { service: "Service name" } });
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      narrowedPage([{ service: "example-api", commits: 96 }])
    );

    renderPoint();

    expect(
      await screen.findByText("Rows where Service name is example-api")
    ).toBeInTheDocument();
  });

  it("draws all rows from the top after Show all rows", async () => {
    const user = userEvent.setup();
    vi.mocked(customClient.fetchDashboardDrilldownPage)
      .mockResolvedValueOnce(
        narrowedPage([{ service: "example-api", commits: 96 }])
      )
      .mockResolvedValue(
        page([
          { service: "example-api", commits: 96 },
          { service: "example-web", commits: 128 },
        ])
      );
    renderPoint();
    await screen.findByText("Rows where Service is example-api");
    const scroller = () => screen.getByRole("table").parentElement!;
    scroller().scrollTop = 480;

    await user.click(screen.getByRole("button", { name: "Show all rows" }));

    expect(await screen.findByText("example-web")).toBeInTheDocument();
    expect(scroller().scrollTop).toBe(0);
  });

  it("names only the roles the service narrowed by", async () => {
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      narrowedPage([{ service: "example-api", commits: 96 }])
    );

    renderPoint({ x: "example-api", series: "web" });

    expect(
      await screen.findByText("Rows where Service is example-api")
    ).toBeInTheDocument();
    expect(screen.queryByText(/web/)).not.toBeInTheDocument();
  });

  it("carries the mark to the next page", async () => {
    vi.mocked(customClient.fetchDashboardDrilldownPage)
      .mockResolvedValueOnce(
        narrowedPage([{ service: "example-api", commits: 96 }], POINT, {
          next_cursor: "c1",
        })
      )
      .mockResolvedValue(narrowedPage([{ service: "example-api", commits: 7 }]));

    renderPoint();

    expect(await screen.findByText("7")).toBeInTheDocument();
    expect(customClient.fetchDashboardDrilldownPage).toHaveBeenLastCalledWith(
      "board",
      "w1",
      { point: POINT, limit: 100, cursor: "c1" },
      expect.anything()
    );
  });

  it("says no row is behind the mark rather than drawing an empty table", async () => {
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      narrowedPage([])
    );

    renderPoint();

    expect(
      await screen.findByText("No rows where Service is example-api.")
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Show all rows" })
    ).toBeInTheDocument();
  });

  it("offers all rows beside Retry when the service refuses the mark", async () => {
    const user = userEvent.setup();
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage)
      .mockRejectedValueOnce(
        new CustomApiError(400, { detail: "the point is outside the range" })
      )
      .mockResolvedValue(page([{ service: "example-web", commits: 128 }]));

    renderPoint();
    await screen.findByRole("button", { name: "Retry" });

    await user.click(screen.getByRole("button", { name: "Show all rows" }));

    expect(await screen.findByText("example-web")).toBeInTheDocument();
    expect(customClient.fetchDashboardDrilldownPage).toHaveBeenLastCalledWith(
      "board",
      "w1",
      { limit: 100, cursor: undefined },
      expect.anything()
    );
  });

  it("says the rows are not narrowed when no point could be read from the mark", async () => {
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      page([{ service: "example-web", commits: 128 }])
    );

    renderMark({ kind: "unread" });

    expect(
      await screen.findByText(
        "Couldn't narrow the rows to the clicked mark, so all rows show."
      )
    ).toBeInTheDocument();
    expect(customClient.fetchDashboardDrilldownPage).toHaveBeenCalledWith(
      "board",
      "w1",
      { limit: 100, cursor: undefined },
      expect.anything()
    );
  });

  it("says the rows are not narrowed when the service applied no role of the mark", async () => {
    vi.mocked(customClient.fetchMetric).mockResolvedValue(CLOCKLESS);
    vi.mocked(customClient.fetchDashboardDrilldownPage).mockResolvedValue(
      narrowedPage([{ service: "example-web", commits: 128 }], {})
    );

    renderPoint();

    expect(
      await screen.findByText(
        "Couldn't narrow the rows to the clicked mark, so all rows show."
      )
    ).toBeInTheDocument();
  });
});
