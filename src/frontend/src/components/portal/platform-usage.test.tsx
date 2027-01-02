// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});

import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// WORKAROUND: Recharts draws nothing without a real layout, so the primitives report their props as data attributes.
vi.mock("recharts", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  BarChart: ({
    data,
    children,
  }: {
    data: unknown[];
    children: React.ReactNode;
  }) => (
    <div data-testid="plot" data-rows={JSON.stringify(data)}>
      {children}
    </div>
  ),
  XAxis: ({ dataKey }: { dataKey: string }) => (
    <div data-testid="x-axis" data-key={dataKey} />
  ),
  CartesianGrid: () => <div data-testid="grid" />,
}));

vi.mock("@gears-frontx/ui-kit", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  ChartContainer: ({ children }: { children: React.ReactNode }) => (
    <div data-testid="chart">{children}</div>
  ),
  ChartTooltip: () => <div data-testid="tooltip" />,
  ChartTooltipContent: () => <div data-testid="tooltip-content" />,
}));

vi.mock("@/components/chart-series", () => ({
  ChartBar: ({ dataKey }: { dataKey: string }) => (
    <div data-testid="bar" data-key={dataKey} />
  ),
  YAxis: () => <div data-testid="y-axis" />,
}));

type Asked = { since: string; until: string };
type Order = { sort: string; direction: "asc" | "desc" } | null;

const mocks = vi.hoisted(() => ({
  counts: [] as number[],
  summary: null as unknown,
  people: [] as unknown[],
  peopleFailed: false,
  pages: [] as unknown[],
  asked: [] as Asked[],
  peopleAsked: [] as Order[],
  peopleSearched: [] as string[],
  pagesAsked: [] as Order[],
  actionsAsked: [] as Order[],
  feedbackAsked: [] as Asked[],
  feedbackDirection: [] as Array<"asc" | "desc" | null>,
  feedback: null as unknown,
}));
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => {
    mocks.counts.push(count);
    return {
      getVirtualItems: () =>
        Array.from({ length: count }, (_, index) => ({ index, start: index * 44 })),
      getTotalSize: () => count * 44,
      measureElement: () => {},
    };
  },
}));

const SUMMARY = {
  since: "2026-08-01",
  until: "2026-08-03",
  totals: { visits: 5, visitors: 2, page_views: 9 },
  by_day: [
    { day: "2026-08-01", visits: 3, visitors: 2 },
    { day: "2026-08-03", visits: 2, visitors: 1 },
  ],
};

function listOf(items: unknown[]) {
  return { data: { since: "2026-08-01", until: "2026-08-03", items }, isPending: false, isError: false };
}

vi.mock("@/queries/usage", () => ({
  useUsageSummary: (range: Asked) => {
    mocks.asked.push(range);
    return { data: mocks.summary ?? SUMMARY, isPending: false, isError: false };
  },
  useUsagePeople: (_: Asked, order: Order, search: string) => {
    mocks.peopleAsked.push(order);
    mocks.peopleSearched.push(search);
    if (mocks.peopleFailed) return { data: undefined, isPending: false, isError: true };
    return listOf(mocks.people);
  },
  useUsagePages: (_: Asked, order: Order) => {
    mocks.pagesAsked.push(order);
    return listOf(mocks.pages);
  },
  useUsageActions: (_: Asked, order: Order) => {
    mocks.actionsAsked.push(order);
    return listOf([{ event_name: "drill", target: "pr_cycle_time", opens: 3, people: 2 }]);
  },
}));

const FEEDBACK = {
  since: "2026-08-01",
  until: "2026-08-03",
  items: [
    {
      feedback_id: "f-1",
      ts: "2026-08-02 11:20:00",
      person_id: "00000000-0000-0000-0000-0000000000aa",
      display_name: "Alice Example",
      username: "alice",
      message: "The cohort control does not say what it compares against.",
      path: "/portal/overview",
    },
  ],
};

vi.mock("@/queries/feedback", () => ({
  useFeedbackList: (range: Asked, direction: "asc" | "desc" | null) => {
    mocks.feedbackAsked.push(range);
    mocks.feedbackDirection.push(direction);
    return {
      data: mocks.feedback ?? FEEDBACK,
      isPending: false,
      isError: false,
    };
  },
}));

vi.mock("@/components/widgets/period-selector-bar", () => ({
  PeriodSelectorBar: ({
    period,
    activeRange,
    onPeriodChange,
    onRangeChange,
  }: {
    period: string;
    activeRange?: { from: string; to: string };
    onPeriodChange: (next: string) => void;
    onRangeChange: (range: { from: string; to: string } | null) => void;
  }) => (
    <div
      data-testid="period-bar"
      data-period={period}
      data-from={activeRange?.from}
      data-to={activeRange?.to}
    >
      <button
        data-testid="pick-custom"
        onClick={() => onRangeChange({ from: "2026-01-01", to: "2026-01-07" })}
      />
      <button data-testid="pick-week" onClick={() => onPeriodChange("week")} />
    </div>
  ),
}));

import { resolveDateRange } from "@/api/period-to-date-range";

import { portalRouter } from "@/test/portal-router";

import { PlatformUsage } from "./platform-usage";

const VISITOR = {
  person_id: "4d1f0a6c-0000-4000-8000-0000000000bb",
  display_name: "Grace Example",
  username: "grace",
  visits: 2,
  page_views: 3,
  last_seen: "2026-08-02 10:00:00.000",
};

function table(name: string) {
  return within(screen.getByRole("table", { name }));
}

function header(tableName: string, column: RegExp) {
  return table(tableName).getByRole("columnheader", { name: column });
}

function clickHeader(tableName: string, column: RegExp) {
  fireEvent.click(table(tableName).getByRole("button", { name: column }));
}

describe("PlatformUsage", () => {
  beforeEach(() => {
    mocks.summary = null;
    mocks.feedback = null;
    mocks.people = [VISITOR];
    mocks.peopleFailed = false;
    mocks.pages = [{ path: "/portal/overview", views: 4, visitors: 2 }];
    mocks.counts.length = 0;
    mocks.asked.length = 0;
    mocks.peopleAsked.length = 0;
    mocks.peopleSearched.length = 0;
    mocks.pagesAsked.length = 0;
    mocks.actionsAsked.length = 0;
    mocks.feedbackAsked.length = 0;
    portalRouter.reset("/manage/usage");
    mocks.feedbackDirection.length = 0;
  });

  it("asks for a period with the same control every other zone uses", () => {
    render(<PlatformUsage />);

    expect(screen.getByTestId("period-bar")).toHaveAttribute("data-period", "month");
    expect(mocks.asked.at(-1)?.since).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  });

  it("names a visitor by handle when the identity rows carry no display name", () => {
    mocks.people = [
      {
        person_id: "4d1f0a6c-0000-4000-8000-0000000000aa",
        display_name: "",
        username: "ada",
        visits: 2,
        page_views: 3,
        last_seen: "2026-08-02 10:00:00.000",
      },
    ];

    render(<PlatformUsage />);

    expect(screen.getByText("ada")).toBeInTheDocument();
    expect(screen.queryByText("4d1f0a6c-0000-4000-8000-0000000000aa")).toBeNull();
  });

  it("counts today without stretching the period it names", () => {
    render(<PlatformUsage />);

    const asked = mocks.asked.at(-1)!;
    expect(asked.until).toBe(new Date().toISOString().slice(0, 10));
    const shared = resolveDateRange("month", null);
    const days = (range: { since: string; until: string }) =>
      (Date.parse(range.until) - Date.parse(range.since)) / 86_400_000;
    expect(days(asked)).toBe(days({ since: shared.from, until: shared.to }));
  });

  it("slides a preset whole to end on the UTC day, keeping its length", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date("2026-08-15T05:00:00Z"));
    try {
      render(<PlatformUsage />);
    } finally {
      vi.useRealTimers();
    }

    expect(mocks.asked.at(-1)).toEqual({ since: "2026-07-16", until: "2026-08-15" });
  });

  it.each([
    { period: "month", pick: null },
    { period: "week", pick: "pick-week" },
    { period: "custom", pick: "pick-custom" },
  ])("names the very window it plots for $period", ({ pick }) => {
    render(<PlatformUsage />);
    if (pick) fireEvent.click(screen.getByTestId(pick));

    const asked = mocks.asked.at(-1)!;
    const bar = screen.getByTestId("period-bar");
    expect(bar).toHaveAttribute("data-from", asked.since);
    expect(bar).toHaveAttribute("data-to", asked.until);
  });

  it("returns to a preset after a custom range", () => {
    render(<PlatformUsage />);

    fireEvent.click(screen.getByTestId("pick-custom"));
    expect(mocks.asked.at(-1)).toEqual({ since: "2026-01-01", until: "2026-01-07" });

    fireEvent.click(screen.getByTestId("pick-week"));
    const asked = mocks.asked.at(-1)!;
    expect(asked.since).not.toBe("2026-01-01");
    const days = (Date.parse(asked.until) - Date.parse(asked.since)) / 86_400_000 + 1;
    expect(days).toBe(7);
  });

  it("hands a long breakdown to the virtualizer instead of rendering all of it", () => {
    mocks.pages = Array.from({ length: 300 }, (_, i) => ({
      path: `/portal/page-${i}`,
      views: 300 - i,
      visitors: 1,
    }));
    render(<PlatformUsage />);

    expect(mocks.counts).toContain(300);
  });

  it("plots visits against the day they happened", () => {
    render(<PlatformUsage />);

    expect(screen.getByTestId("x-axis")).toHaveAttribute("data-key", "day");
    expect(screen.getByTestId("bar")).toHaveAttribute("data-key", "visits");

    const rows = JSON.parse(
      screen.getByTestId("plot").getAttribute("data-rows") ?? "[]",
    ) as Array<{ day: string; visits: number }>;
    expect(rows.map((row) => row.day)).toEqual([
      "2026-08-01",
      "2026-08-02",
      "2026-08-03",
    ]);
  });

  it("draws a day nobody used the product as a zero", () => {
    render(<PlatformUsage />);

    const rows = JSON.parse(
      screen.getByTestId("plot").getAttribute("data-rows") ?? "[]",
    ) as Array<{ day: string; visits: number }>;
    const quiet = rows.find((row) => row.day === "2026-08-02");

    expect(quiet).toEqual({ day: "2026-08-02", visits: 0, visitors: 0 });
  });

  it("reads feedback over the very window the numbers above it cover", () => {
    render(<PlatformUsage />);

    expect(mocks.feedbackAsked.at(-1)).toEqual(mocks.asked.at(-1));
  });

  it("names who sent each piece of feedback", () => {
    render(<PlatformUsage />);

    expect(screen.getByText("Alice Example")).toBeInTheDocument();
    expect(
      screen.getByText("The cohort control does not say what it compares against."),
    ).toBeInTheDocument();
  });

  it("says so plainly when nobody sent anything in the period", () => {
    mocks.feedback = { since: "2026-08-01", until: "2026-08-03", items: [] };
    render(<PlatformUsage />);

    expect(screen.getByText("No feedback in this period")).toBeInTheDocument();
  });

  it("lists who opened it by visits until another order is chosen", () => {
    render(<PlatformUsage />);

    expect(mocks.peopleAsked.at(-1)).toBeNull();
    expect(header("Who opened it", /Visits/)).toHaveAttribute("aria-sort", "descending");
    expect(header("Who opened it", /Last seen/)).toHaveAttribute("aria-sort", "none");
  });

  it("asks for the latest visitors first, then the earliest, then the default again", () => {
    render(<PlatformUsage />);

    clickHeader("Who opened it", /Last seen/);
    expect(mocks.peopleAsked.at(-1)).toEqual({ sort: "last_seen", direction: "desc" });
    expect(portalRouter.search).toMatchObject({ sort: "-last_seen" });
    expect(header("Who opened it", /Last seen/)).toHaveAttribute("aria-sort", "descending");

    clickHeader("Who opened it", /Last seen/);
    expect(mocks.peopleAsked.at(-1)).toEqual({ sort: "last_seen", direction: "asc" });
    expect(header("Who opened it", /Last seen/)).toHaveAttribute("aria-sort", "ascending");

    clickHeader("Who opened it", /Last seen/);
    expect(mocks.peopleAsked.at(-1)).toBeNull();
    expect(portalRouter.search).not.toHaveProperty("sort");
    expect(header("Who opened it", /Visits/)).toHaveAttribute("aria-sort", "descending");
  });

  it("reads visitors in the default order when the link names an unknown column", () => {
    portalRouter.set({ sort: "-not_a_column" });
    render(<PlatformUsage />);

    expect(mocks.peopleAsked.at(-1)).toBeNull();
    expect(header("Who opened it", /Visits/)).toHaveAttribute("aria-sort", "descending");
  });

  it("keeps the visitor sort from the URL", () => {
    portalRouter.set({ sort: "-last_seen" });
    render(<PlatformUsage />);

    expect(mocks.peopleAsked.at(-1)).toEqual({ sort: "last_seen", direction: "desc" });
    expect(header("Who opened it", /Last seen/)).toHaveAttribute("aria-sort", "descending");
  });

  it("flips the default column before returning to it", () => {
    render(<PlatformUsage />);

    clickHeader("Who opened it", /Visits/);
    expect(mocks.peopleAsked.at(-1)).toEqual({ sort: "visits", direction: "asc" });

    clickHeader("Who opened it", /Visits/);
    expect(mocks.peopleAsked.at(-1)).toBeNull();
  });

  it("orders each table on its own", () => {
    render(<PlatformUsage />);

    clickHeader("What they opened", /People/);
    clickHeader("Drill-downs and other actions", /People/);

    expect(mocks.pagesAsked.at(-1)).toEqual({ sort: "visitors", direction: "desc" });
    expect(mocks.actionsAsked.at(-1)).toEqual({ sort: "people", direction: "desc" });
    expect(mocks.peopleAsked.at(-1)).toBeNull();
    expect(portalRouter.search).toMatchObject({ pages: "-visitors", actions: "-people" });
    expect(portalRouter.search).not.toHaveProperty("sort");
  });

  it("keeps the pages and actions sorts from the URL", () => {
    portalRouter.set({ pages: "-visitors", actions: "-people" });
    render(<PlatformUsage />);

    expect(mocks.pagesAsked.at(-1)).toEqual({ sort: "visitors", direction: "desc" });
    expect(mocks.actionsAsked.at(-1)).toEqual({ sort: "people", direction: "desc" });
  });

  it("reads feedback newest first until the reader asks for the oldest", () => {
    render(<PlatformUsage />);

    expect(mocks.feedbackDirection.at(-1)).toBeNull();
    expect(header("What people told us", /When/)).toHaveAttribute("aria-sort", "descending");

    clickHeader("What people told us", /When/);
    expect(mocks.feedbackDirection.at(-1)).toBe("asc");

    clickHeader("What people told us", /When/);
    expect(mocks.feedbackDirection.at(-1)).toBeNull();
  });

  it("keeps a list that failed to load from taking the rest of the page with it", () => {
    mocks.peopleFailed = true;
    render(<PlatformUsage />);

    expect(screen.getByText("Visitors could not be loaded")).toBeInTheDocument();
    expect(table("What they opened").getByText("4")).toBeInTheDocument();
    expect(screen.getByText("visits")).toBeInTheDocument();
  });

  describe("searching who opened it", () => {
    beforeEach(() => {
      vi.useFakeTimers();
    });

    afterEach(() => {
      vi.useRealTimers();
    });

    function type(value: string) {
      fireEvent.change(screen.getByRole("searchbox", { name: "Search visitors" }), {
        target: { value },
      });
    }

    it("asks for the visitors matching what was typed once typing pauses", () => {
      render(<PlatformUsage />);

      type("  ada ");
      expect(mocks.peopleSearched.at(-1)).toBe("");

      act(() => {
        vi.advanceTimersByTime(400);
      });
      expect(mocks.peopleSearched.at(-1)).toBe("ada");
    });

    it("asks for everyone again the moment the box is cleared", () => {
      render(<PlatformUsage />);
      type("ada");
      act(() => {
        vi.advanceTimersByTime(400);
      });

      type("");

      expect(mocks.peopleSearched.at(-1)).toBe("");
    });

    it("says nobody matches rather than that nobody used the product", () => {
      mocks.people = [];
      render(<PlatformUsage />);

      type("ada");
      act(() => {
        vi.advanceTimersByTime(400);
      });

      expect(screen.getByText("Nobody matches “ada”")).toBeInTheDocument();
      expect(screen.getByRole("searchbox", { name: "Search visitors" })).toHaveValue("ada");
    });

    it("keeps the chosen order while searching", () => {
      render(<PlatformUsage />);
      clickHeader("Who opened it", /Last seen/);

      type("ada");
      act(() => {
        vi.advanceTimersByTime(400);
      });

      expect(mocks.peopleAsked.at(-1)).toEqual({ sort: "last_seen", direction: "desc" });
    });
  });
});
