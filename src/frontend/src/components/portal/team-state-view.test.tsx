// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});

import { portalRouter } from "@/test/portal-router";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render as rtlRender, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";

import { headlineMetricKeys } from "@/lib/insight/groups";
import type {
  MetricCollectionConfig,
  NormalizedMetricResult,
} from "@/lib/metrics/collection";
import { MAX_METRICS_PER_REQUEST } from "@/queries/metrics-view";
import type { PeopleListItem } from "@/api/identity-client";
import { identityPerson, peopleFromIdentityTree, pid } from "@/test/identity";
import type { IdentityPerson } from "@/types/insight";

const mocks = vi.hoisted(() => ({
  personId: null as string | null,
  tree: undefined as IdentityPerson | undefined,
  roster: [] as PeopleListItem[],
  gridCollections: [] as MetricCollectionConfig[],
  grid: {
    byKey: new Map<string, NormalizedMetricResult>(),
    previousByKey: new Map<string, NormalizedMetricResult>(),
    isPending: false,
    isFetching: false,
    isError: false,
    refetch: vi.fn(),
  },
}));

vi.mock("@/auth", () => ({
  useViewer: () => ({ email: "boss@x", personId: mocks.personId }),
}));
vi.mock("@/lib/portal/use-cohort-label", () => ({
  useCohortLabel: () => "team",
}));
vi.mock("@/queries/ic-dashboard", () => ({
  useIcPerson: () => ({ data: mocks.tree, isPending: false, isLoading: false, isError: false, refetch: vi.fn() }),
}));
vi.mock("@/queries/identity-me", () => ({
  useVisibilityPolicy: () => ({
    policy: "org_chart",
    isFlat: false,
    isPending: false,
  }),
}));
vi.mock("@/queries/visible-roster", () => ({
  useVisibleRoster: () => ({
    roster: mocks.roster,
    isPending: false,
    isError: false,
    retry: () => {},
  }),
}));
vi.mock("@/queries/member-grid", () => ({
  useMemberGridData: (collection: MetricCollectionConfig) => {
    mocks.gridCollections.push(collection);
    return mocks.grid;
  },
}));
vi.mock("@/hooks/use-portal-period", () => ({
  usePortalPeriod: () => ({ period: "week", dateRange: { from: "2026-07-20", to: "2026-07-26" } }),
}));


import { TeamStateView } from "./team-state-view";

const person = (label: string, subs: IdentityPerson[] = []): IdentityPerson =>
  identityPerson(label, {}, subs);


function metric(
  key: string,
  period: Array<[string, number | null]>,
  over: Partial<NormalizedMetricResult> = {},
): NormalizedMetricResult {
  return {
    metric_key: key,
    label: over.label ?? key,
    unit: null,
    computation: "sum",
    format: "integer",
    direction: "higher_is_better",
    period: { view: "period", values: period.map(([entity_id, value]) => ({ entity_id, value })) },
    peer: { view: "peer", values: period.map(([entity_id, value]) => ({ entity_id, target_value: value })) },
    ...over,
  } as unknown as NormalizedMetricResult;
}

function render(ui: ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return rtlRender(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

const LABELS = ["d", "a", "c", "b"];
const MEMBER_LABELS = ["boss", ...LABELS];
const MEMBER_IDS = MEMBER_LABELS.map(pid);

beforeEach(() => {
  mocks.personId = pid("boss");
  mocks.tree = person("boss", LABELS.map((l) => person(l)));
  mocks.roster = peopleFromIdentityTree(mocks.tree);
  mocks.gridCollections = [];
  mocks.grid.isPending = false;
  mocks.grid.isError = false;
  mocks.grid.byKey = new Map([
    ["git.default_branch_prs_merged", metric("git.default_branch_prs_merged", [[pid("boss"), 50], [pid("a"), 10], [pid("b"), 20], [pid("c"), 30], [pid("d"), 40]], { label: "PRs merged" })],
    ["collab.focus_time_pct", metric("collab.focus_time_pct", [[pid("boss"), 80], [pid("a"), 40], [pid("b"), 50], [pid("c"), 60], [pid("d"), 70]], {
      computation: "avg",
      label: "Time Outside Meetings",
      format: "percent",
    } as never)],
    ["tasks.closed", metric("tasks.closed", MEMBER_IDS.map((id) => [id, null]), { label: "Tasks closed" })],
  ]);
  mocks.grid.previousByKey = new Map();
  act(() => {
    portalRouter.reset();
    portalRouter.set({ slice: undefined });
    portalRouter.set({ scope: undefined, direct: false });
  });
});

describe("TeamStateView", () => {
  it("seeds its counter with a metric the view draws a column for", () => {
    expect(headlineMetricKeys()).toContain("git.default_branch_prs_merged");
  });

  it("keeps the headline grid within one request's metric cap", () => {
    render(<TeamStateView />);

    const requested = mocks.gridCollections.map((c) => c.metrics.length);
    expect(Math.min(...requested)).toBeGreaterThan(0);
    expect(Math.max(...requested)).toBeLessThanOrEqual(MAX_METRICS_PER_REQUEST);
  });

  it("renders the scope header and every member row", () => {
    render(<TeamStateView />);
    expect(screen.getByText("boss's team")).toBeInTheDocument();
    expect(screen.getByText(/5 people · state & attention/)).toBeInTheDocument();
    for (const label of MEMBER_LABELS) {
      expect(screen.getByText(label)).toBeInTheDocument();
    }
    expect(
      within(screen.getByRole("table"))
        .getAllByRole("rowheader")
        .map((header) => header.textContent),
    ).toEqual(MEMBER_LABELS);
    expect(
      screen.getByRole("button", { name: "Filter people, all 5 shown" }),
    ).toBeInTheDocument();
  });

  it("shows only selected people without changing the team scope", async () => {
    const user = userEvent.setup();
    render(<TeamStateView />);

    await user.click(
      screen.getByRole("button", { name: "Filter people, all 5 shown" }),
    );
    await user.click(screen.getByRole("button", { name: "None" }));
    await user.click(screen.getByRole("checkbox", { name: "boss" }));
    await user.click(screen.getByRole("checkbox", { name: "c" }));

    expect(
      within(screen.getByRole("table"))
        .getAllByRole("rowheader")
        .map((header) => header.textContent),
    ).toEqual(["boss", "c"]);
    expect(screen.getByText(/5 people · state & attention/)).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Filter people, 2 of 5 shown" }),
    ).toBeInTheDocument();
  });

  it("shows an empty selection state and restores all people", async () => {
    const user = userEvent.setup();
    render(<TeamStateView />);

    await user.click(
      screen.getByRole("button", { name: "Filter people, all 5 shown" }),
    );
    await user.click(screen.getByRole("button", { name: "None" }));

    expect(screen.getByText("No people selected.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Show all" }));
    expect(
      within(screen.getByRole("table"))
        .getAllByRole("rowheader")
        .map((header) => header.textContent),
    ).toEqual(MEMBER_LABELS);
  });

  it("resets the selection when the manager scope changes", async () => {
    const user = userEvent.setup();
    render(<TeamStateView />);

    await user.click(
      screen.getByRole("button", { name: "Filter people, all 5 shown" }),
    );
    await user.click(screen.getByRole("button", { name: "None" }));
    await user.click(screen.getByRole("checkbox", { name: "boss" }));

    act(() => portalRouter.set({ scope: pid("c") }));

    expect(
      screen.getByRole("button", { name: "Filter people, all 1 shown" }),
    ).toBeInTheDocument();
    expect(
      within(screen.getByRole("table"))
        .getAllByRole("rowheader")
        .map((header) => header.textContent),
    ).toEqual(["c"]);
  });

  it("keeps the selected people who stay in the team when direct reports mode changes", async () => {
    mocks.tree = person("boss", [
      person("a", [person("c")]),
      person("b"),
    ]);
    mocks.roster = peopleFromIdentityTree(mocks.tree);
    const user = userEvent.setup();
    render(<TeamStateView />);

    await user.click(
      screen.getByRole("button", { name: "Filter people, all 4 shown" }),
    );
    await user.click(screen.getByRole("button", { name: "None" }));
    await user.click(screen.getByRole("checkbox", { name: "boss" }));

    act(() => portalRouter.set({ direct: true }));

    expect(
      screen.getByRole("button", { name: "Filter people, 1 of 3 shown" }),
    ).toBeInTheDocument();
    expect(
      within(screen.getByRole("table"))
        .getAllByRole("rowheader")
        .map((header) => header.textContent),
    ).toEqual(["boss"]);
  });

  it("sums counters into a team total and medians ratios — never the reverse", () => {
    render(<TeamStateView />);
    expect(screen.getByText("150")).toBeInTheDocument();
    expect(screen.getAllByText("team total").length).toBeGreaterThan(0);
    expect(screen.getAllByText("60%").length).toBeGreaterThan(0);
    expect(screen.getAllByText("team median").length).toBeGreaterThan(0);
  });

  it("drops a column that has no data for anyone (honest, not zero-filled)", () => {
    render(<TeamStateView />);
    expect(screen.queryByText("Tasks closed")).not.toBeInTheDocument();
  });

  it("keeps the steady attention note when nobody diverges", () => {
    render(<TeamStateView />);
    expect(screen.getByText("All 5 people are in their usual range this period.")).toBeInTheDocument();
    expect(screen.getByText("Nothing stands out this period.")).toBeInTheDocument();
  });

  it("includes the manager in needs attention", () => {
    mocks.grid.byKey.set(
      "git.default_branch_prs_merged",
      metric("git.default_branch_prs_merged", [[pid("boss"), 0], [pid("a"), 10], [pid("b"), 20], [pid("c"), 30], [pid("d"), 40]], { label: "PRs merged" }),
    );

    render(<TeamStateView />);

    expect(screen.getByText(/1 of 5 people stands out this period/)).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: /PRs merged/, expanded: false }),
    );
    expect(screen.getAllByText("boss")).toHaveLength(2);
  });

  it("shows a manager with no reports as a one-person scope", () => {
    mocks.tree = person("boss");
    mocks.roster = peopleFromIdentityTree(mocks.tree);
    render(<TeamStateView />);
    expect(screen.getByText(/1 people · state & attention/)).toBeInTheDocument();
    expect(screen.getByText("boss")).toBeInTheDocument();
  });
});
