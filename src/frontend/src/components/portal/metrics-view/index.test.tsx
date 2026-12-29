// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});

import { portalRouter } from "@/test/portal-router";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Workbook } from "exceljs";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { MetricDefinition } from "@/api/metric-definitions-client";
import type { PeopleListItem } from "@/api/identity-client";
import type { PersonalMetric } from "@/api/personal-metrics-client";
import type { NormalizedMetricResult } from "@/lib/metrics/collection";
import i18n from "@/i18n";
import {
  setMetricsViewPaneShown,
  useMetricsViewPaneShown,
} from "@/lib/portal/metrics-view-pane";
import { parseNavPolicy, type InstanceNavPolicy } from "@/lib/portal/nav-policy";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import {
  personalDefinition,
  type PersonalMetricDefinition,
} from "@/lib/portal/personal-metrics";
import { EvidenceDialogContext } from "@/components/metric-evidence-context";
import { identityPerson, peopleFromIdentityTree, pid } from "@/test/identity";

const mocks = vi.hoisted(() => ({
  personId: null as string | null,
  layout: "wide" as "phone" | "narrow" | "wide",
  roster: [] as PeopleListItem[],
  rosterPending: false,
  rosterError: false,
  definitions: [] as MetricDefinition[],
  personal: [] as PersonalMetricDefinition[],
  personalCatalogError: false,
  personalCatalogPending: false,
  requestedKeys: [] as readonly string[],
  requestedIds: [] as readonly string[],
  requestedPeriods: [] as Array<{ ids: readonly string[]; from: string; to: string }>,
  byPeriod: new Map<string, Map<string, NormalizedMetricResult>>(),
  teamByPeriod: new Map<string, Map<string, number | null>>(),
  requestedTeams: [] as Array<string | null>,
  definitionsError: false,
  refetchDefinitions: vi.fn(),
  downloadBlob: vi.fn<(blob: Blob, filename: string) => void>(),
  fetchPersonalRecords: vi.fn(),
  policy: null as InstanceNavPolicy | null,
  data: {
    byKey: new Map<string, NormalizedMetricResult>(),
    isPending: false,
    isError: false,
    personalPending: new Set<string>() as ReadonlySet<string>,
    personalFailed: new Set<string>() as ReadonlySet<string>,
    refetch: vi.fn(),
  },
}));

vi.mock("@/api/personal-metrics-client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/api/personal-metrics-client")>()),
  fetchPersonalRecords: mocks.fetchPersonalRecords,
}));
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getVirtualItems: () =>
      Array.from({ length: count }, (_, index) => ({ index, start: index * 44 })),
    getTotalSize: () => count * 44,
    measureElement: vi.fn(),
  }),
}));
vi.mock("@/lib/download", () => ({ downloadBlob: mocks.downloadBlob }));
vi.mock("@/auth", () => ({
  useViewer: () => ({ email: "boss@x", personId: mocks.personId }),
}));
vi.mock("@/lib/portal/nav-policy", async () => {
  const actual = await vi.importActual<typeof import("@/lib/portal/nav-policy")>(
    "@/lib/portal/nav-policy",
  );
  return { ...actual, navPolicy: () => mocks.policy ?? actual.EMPTY_NAV_POLICY };
});
vi.mock("@/queries/identity-me", () => ({
  useVisibilityPolicy: () => ({ policy: "org_chart", isFlat: false, isPending: false }),
}));
vi.mock("@/queries/visible-roster", () => ({
  useVisibleRoster: () => ({
    roster: mocks.roster,
    isPending: mocks.rosterPending,
    isError: mocks.rosterError,
    retry: () => {},
  }),
}));
vi.mock("@/queries/metric-definitions", () => ({
  useMetricDefinition: () => null,
  useMetricDefinitionsResponse: () => ({
    data: { metrics: mocks.definitions },
    isPending: false,
    isError: mocks.definitionsError,
    refetch: mocks.refetchDefinitions,
  }),
}));
vi.mock("@/queries/metrics-view", () => ({
  useMetricsViewData: (
    keys: readonly string[],
    ids: readonly string[],
    range: { from: string; to: string },
    _personal?: unknown,
    team?: { id: string } | null,
  ) => {
    if (ids.length === 0) {
      return { byKey: new Map(), isPending: false, isError: false, refetch: vi.fn() };
    }
    mocks.requestedKeys = keys;
    mocks.requestedIds = ids;
    mocks.requestedPeriods.push({ ids, from: range.from, to: range.to });
    mocks.requestedTeams.push(team?.id ?? null);
    const byKey = mocks.byPeriod.get(range.from);
    const teamValues = mocks.teamByPeriod.get(range.from) ?? new Map();
    return byKey ? { ...mocks.data, byKey, teamValues } : { ...mocks.data, teamValues };
  },
  usePersonalMetricDefinitions: () => ({
    data: mocks.personalCatalogError || mocks.personalCatalogPending ? undefined : mocks.personal,
    isPending: mocks.personalCatalogPending,
    isError: mocks.personalCatalogError,
  }),
}));
vi.mock("@/lib/portal/use-shell-layout", () => ({
  useShellLayout: () => mocks.layout,
}));
vi.mock("@/hooks/use-portal-period", () => ({
  usePortalPeriod: () => ({
    period: "month",
    dateRange: { from: "2026-07-01", to: "2026-07-31" },
  }),
}));

import { MetricsView } from "./index";

function definition(
  key: string,
  label: string,
  over: Partial<MetricDefinition> = {},
): MetricDefinition {
  return {
    metric_key: key,
    entity_type: "person",
    label,
    short_label: null,
    description: null,
    explanation: null,
    unit: null,
    format: "integer",
    direction: "higher_is_better",
    dimensions: [],
    is_enabled: true,
    schema_status: "ok",
    schema_error_code: null,
    first_observed_date: "2026-01-01",
    last_observed_date: "2026-07-31",
    ...over,
  } as MetricDefinition;
}

function result(
  key: string,
  label: string,
  values: Array<[string, number | null]>,
  over: Partial<NormalizedMetricResult> = {},
): NormalizedMetricResult {
  return {
    metric_key: key,
    label,
    unit: null,
    computation: "sum",
    format: "integer",
    direction: "higher_is_better",
    period: {
      view: "period",
      values: values.map(([entity_id, value]) => ({ entity_id, value })),
    },
    ...over,
  } as NormalizedMetricResult;
}

async function compare(user: ReturnType<typeof userEvent.setup>, names: readonly string[]) {
  await user.click(screen.getByRole("button", { name: "Compare" }));
  for (const name of names) await user.click(screen.getByRole("checkbox", { name }));
  await user.click(screen.getByRole("button", { name: `Compare (${names.length})` }));
}

const PERIOD = "2026-07-01 – 2026-07-31";

async function download(user: ReturnType<typeof userEvent.setup>, format: string) {
  await user.click(screen.getByRole("button", { name: "Download" }));
  await user.click(await screen.findByRole("menuitem", { name: format }));
  await waitFor(() => expect(mocks.downloadBlob).toHaveBeenCalled());
  return mocks.downloadBlob.mock.calls.at(-1)!;
}

async function downloadCsv(user: ReturnType<typeof userEvent.setup>) {
  const [blob, filename] = await download(user, "CSV (.csv)");
  const text = (await blob.text()).replace(/^\uFEFF/, "").trimEnd();
  return { filename, lines: text.split("\r\n").map((line) => line.split(",")) };
}

function lineResult(key: string, label: string, values: Array<[string, number]>) {
  return result(key, label, values, {
    unit: "lines",
    drilldown: { granularity: ["event"] },
    selection: {
      metric_key: key,
      entity: { type: "person", ids: values.map(([id]) => id) },
      period: { from: "2026-07-01", to: "2026-07-31" },
      filters: [],
    },
  } as Partial<NormalizedMetricResult>);
}

function addLineMetrics(values: Array<[string, number, number]>) {
  mocks.definitions.push(
    definition("git.default_branch_lines_added", "Lines added", { unit: "lines" }),
    definition("git.default_branch_lines_removed", "Lines removed", { unit: "lines" }),
  );
  mocks.data.byKey.set(
    "git.default_branch_lines_added",
    lineResult(
      "git.default_branch_lines_added",
      "Lines added",
      values.map(([id, added]) => [id, added]),
    ),
  );
  mocks.data.byKey.set(
    "git.default_branch_lines_removed",
    lineResult(
      "git.default_branch_lines_removed",
      "Lines removed",
      values.map(([id, , removed]) => [id, removed]),
    ),
  );
}

const LINKED = "git.default_branch_commits,tasks.closed,collab.messages_sent";

const rowHeaders = () =>
  within(screen.getByRole("table"))
    .getAllByRole("rowheader")
    .map((header) => header.textContent);

beforeEach(() => {
  const tree = identityPerson("boss", {}, [
    identityPerson("a", {}, [identityPerson("c")]),
    identityPerson("b"),
  ]);
  mocks.personId = pid("boss");
  mocks.layout = "wide";
  mocks.definitionsError = false;
  mocks.refetchDefinitions.mockReset();
  mocks.downloadBlob.mockReset();
  mocks.policy = null;
  mocks.roster = peopleFromIdentityTree(tree);
  mocks.rosterPending = false;
  mocks.rosterError = false;
  mocks.definitions = [
    definition("collab.messages_sent", "Messages"),
    definition("git.default_branch_commits", "Default branch commits"),
    definition("tasks.closed", "Tasks closed"),
    definition("ci.runs", "CI runs", { entity_type: "tenant" }),
  ];
  mocks.data.isPending = false;
  mocks.data.isError = false;
  mocks.data.personalPending = new Set();
  mocks.data.personalFailed = new Set();
  mocks.personal = [];
  mocks.personalCatalogError = false;
  mocks.personalCatalogPending = false;
  mocks.requestedPeriods = [];
  mocks.byPeriod = new Map();
  mocks.teamByPeriod = new Map();
  mocks.requestedTeams = [];
  mocks.data.byKey = new Map([
    [
      "git.default_branch_commits",
      result(
        "git.default_branch_commits",
        "Default branch commits",
        [
          [pid("boss"), 50],
          [pid("a"), 10],
          [pid("b"), 20],
          [pid("c"), 30],
        ],
        {
          short_label: "Commits",
          drilldown: { granularity: ["event"] },
          selection: {
            metric_key: "git.default_branch_commits",
            entity: { type: "person", ids: [pid("boss")] },
            period: { from: "2026-07-01", to: "2026-07-31" },
            filters: [],
          },
        },
      ),
    ],
    [
      "collab.messages_sent",
      result("collab.messages_sent", "Messages", [
        [pid("a"), 4],
        [pid("b"), 6],
      ]),
    ],
    [
      "tasks.closed",
      result("tasks.closed", "Tasks closed", [
        [pid("a"), null],
        [pid("b"), null],
      ]),
    ],
  ]);
  act(() => {
    portalRouter.reset(`/people/${pid("boss")}/team/metrics`);
    portalRouter.set({
      scope: undefined,
      direct: false,
      metrics: LINKED,
      compare: undefined,
      team: undefined,
      change: undefined,
      weeks: undefined,
    });
    setMetricsViewPaneShown(false);
  });
  delete window.__INSIGHT_CONFIG__;
  window.localStorage.clear();
});

describe("MetricsView", () => {
  it("opens on the scope's manager with their direct reports under them", () => {
    render(<MetricsView />);

    expect(rowHeaders()).toEqual(["boss", "a", "b"]);
  });

  it("counts the people in view above the table, and nothing else", () => {
    render(<MetricsView />);

    expect(screen.getByText(/^\d+ people$/)).toBeInTheDocument();
    expect(screen.queryByText(/metrics with data/)).toBeNull();
  });

  it("names both people above a comparison of two", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await compare(user, ["a", "b"]);

    expect(screen.getByText("Comparing a and b")).toBeInTheDocument();
  });

  it("counts the people above a comparison of three or more", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await compare(user, ["a", "b", "c"]);

    expect(screen.getByText("Comparing 3 people")).toBeInTheDocument();
  });

  it("counts the people compared on the Compare button while a comparison is open", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await compare(user, ["a", "b"]);
    expect(screen.getByRole("button", { name: "People · 2" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Exit compare" }));
    expect(screen.getByRole("button", { name: "Compare" })).toBeInTheDocument();
  });

  it("shows a manager's reports once expanded", async () => {
    render(<MetricsView />);

    await userEvent.click(screen.getByRole("button", { name: "Expand a" }));

    expect(rowHeaders()).toEqual(["boss", "a", "c", "b"]);
  });

  it("opens every manager at once", async () => {
    render(<MetricsView />);

    await userEvent.click(screen.getByRole("button", { name: "Expand all" }));

    expect(rowHeaders()).toEqual(["boss", "a", "c", "b"]);
  });

  it("names every metric column in full, under its family", () => {
    render(<MetricsView />);

    expect(screen.getByRole("columnheader", { name: /^Default branch commits/ })).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: "Development · Git" })).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: /^Messages/ })).toBeInTheDocument();
    expect(screen.queryByRole("columnheader", { name: /Tasks closed/ })).not.toBeInTheDocument();
  });

  it("shows each person's value as plain text in its cell", () => {
    render(<MetricsView />);

    const rowOfB = screen
      .getAllByRole("rowheader")
      .find((header) => header.textContent === "b")!
      .closest("tr")!;

    expect(
      within(rowOfB)
        .getAllByRole("cell")
        .map((cell) => cell.textContent),
    ).toEqual(["20", "6"]);
  });

  it("writes a count unit once, in its header, and only the number in each cell", () => {
    mocks.definitions.push(definition("git.pr_size", "PR size"));
    mocks.data.byKey.set(
      "git.pr_size",
      result("git.pr_size", "PR size", [[pid("b"), 237]], { unit: "lines" }),
    );
    act(() => portalRouter.set({ metrics: `${LINKED},git.pr_size` }));
    render(<MetricsView />);

    const header = screen.getByRole("columnheader", { name: /PR size/ });
    const rowOfB = screen
      .getAllByRole("rowheader")
      .find((cell) => cell.textContent === "b")!
      .closest("tr")!;

    expect(header).toHaveTextContent("PR sizeTotal · lines");
    expect(within(rowOfB).getAllByRole("cell").map((cell) => cell.textContent)).toContain("237");
  });

  it("keeps a duration's units in each cell", () => {
    mocks.definitions.push(definition("git.pr_cycle_time_h", "Cycle time"));
    mocks.data.byKey.set(
      "git.pr_cycle_time_h",
      result("git.pr_cycle_time_h", "Cycle time", [[pid("b"), 2.25]], { unit: "h", format: "decimal" }),
    );
    act(() => portalRouter.set({ metrics: `${LINKED},git.pr_cycle_time_h` }));
    render(<MetricsView />);

    const rowOfB = screen
      .getAllByRole("rowheader")
      .find((cell) => cell.textContent === "b")!
      .closest("tr")!;

    expect(within(rowOfB).getAllByRole("cell").map((cell) => cell.textContent)).toContain(
      "2 h 15 min",
    );
  });

  it("shows each person's role beside their name, in the table and in a comparison", async () => {
    mocks.roster = peopleFromIdentityTree(
      identityPerson("boss", {}, [
        identityPerson("a", {}, [identityPerson("c")]),
        identityPerson("b", { job_title: "Software Engineer" }),
      ]),
    );
    const user = userEvent.setup();
    render(<MetricsView />);

    expect(within(screen.getByText("Software Engineer").closest("tr")!).getByRole("button", { name: "b" })).toBeInTheDocument();

    await compare(user, ["a", "b"]);

    expect(screen.getByRole("columnheader", { name: /^b/ })).toHaveTextContent("Software Engineer");
  });

  it("asks for the metric catalog again when Retry is pressed after it failed", async () => {
    mocks.definitionsError = true;
    render(<MetricsView />);

    await userEvent.click(screen.getByRole("button", { name: "Retry" }));

    expect(mocks.refetchDefinitions).toHaveBeenCalled();
  });

  it("asks for the linked person-level metrics, defaults first, then in family order", () => {
    act(() =>
      portalRouter.set({ metrics: "collab.messages_sent,tasks.closed,git.default_branch_commits" }),
    );
    render(<MetricsView />);

    expect(mocks.requestedKeys).toEqual([
      "tasks.closed",
      "git.default_branch_commits",
      "collab.messages_sent",
    ]);
  });

  it("leaves out a metric no person section shows", () => {
    mocks.definitions.push(definition("git.prs_created", "PRs opened, any branch"));

    render(<MetricsView />);

    expect(mocks.requestedKeys).not.toContain("git.prs_created");
    expect(
      screen.queryByRole("columnheader", { name: /PRs opened, any branch/ }),
    ).not.toBeInTheDocument();
  });

  it("keeps a personal metric no person section shows", () => {
    mocks.definitions.push(
      definition("personal.velocity", "Velocity", { last_observed_date: null }),
    );

    render(<MetricsView />);

    expect(screen.getByRole("button", { name: "Metrics: 3 of 4" })).toBeInTheDocument();
  });

  it("leaves out the metrics of a person section this install plans", () => {
    mocks.policy = parseNavPolicy({ planned: ["zone:person/section:collaboration"] });

    render(<MetricsView />);

    expect(mocks.requestedKeys).toEqual(["tasks.closed", "git.default_branch_commits"]);
  });

  it("drops a metric the reader unticks", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 3 of 3" }));
    await user.click(screen.getByRole("checkbox", { name: "Messages" }));

    expect(mocks.requestedKeys).toEqual(["tasks.closed", "git.default_branch_commits"]);
    expect(screen.queryByRole("columnheader", { name: /Messages/ })).not.toBeInTheDocument();
  });

  it("clears every metric at once, and brings them all back", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 3 of 3" }));
    await user.click(screen.getByRole("button", { name: "Clear all metrics" }));

    expect(mocks.requestedKeys).toEqual([]);
    expect(screen.getByText("No metrics picked.")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Select all metrics" }));

    expect(mocks.requestedKeys).toEqual(["tasks.closed", "git.default_branch_commits", "collab.messages_sent"]);
  });

  it("counts the picked metrics in the picker's top bar", async () => {
    mocks.definitions.push(
      definition("git.default_branch_prs_merged", "PRs merged"),
      definition("tasks.bugs_fixed", "Bugs fixed"),
      definition("tasks.reopen_rate", "Reopen rate"),
    );
    act(() =>
      portalRouter.set({
        metrics: "git.default_branch_prs_merged,tasks.bugs_fixed,tasks.reopen_rate",
      }),
    );
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 3 of 6" }));

    expect(screen.getByText("3 selected")).toBeInTheDocument();
  });

  it("drops a metric key that the catalogue does not offer", async () => {
    act(() => portalRouter.set({ metrics: "git.not_a_real_metric" }));
    render(<MetricsView />);

    await waitFor(() => expect(portalRouter.search.metrics).toBeUndefined());
    expect(screen.getByRole("button", { name: "Metrics: 1 of 3" })).toBeInTheDocument();
    expect(mocks.requestedKeys).toEqual(["tasks.closed"]);
  });

  it("restores the default set when Reset to defaults is pressed", async () => {
    act(() => portalRouter.set({ metrics: "collab.messages_sent" }));
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 1 of 3" }));
    await user.click(screen.getByRole("button", { name: "Reset to defaults" }));

    expect(portalRouter.search.metrics).toBeUndefined();
    expect(mocks.requestedKeys).toEqual(["tasks.closed"]);
  });

  it("names every catalog metric in the link on Select all, apart from Reset to defaults", async () => {
    act(() => portalRouter.set({ metrics: "tasks.closed" }));
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 1 of 3" }));
    await user.click(screen.getByRole("button", { name: "Select all metrics" }));

    expect(portalRouter.search.metrics).toBe(
      "git.default_branch_commits,tasks.closed,collab.messages_sent",
    );
  });

  it("keeps the picker open while a metric's description card is open", async () => {
    mocks.definitions[0] = definition("collab.messages_sent", "Messages", {
      description: "Messages sent in team channels.",
    });
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 3 of 3" }));
    await user.click(screen.getByRole("button", { name: "About Messages" }));
    await user.click(screen.getByText("Messages sent in team channels."));

    expect(screen.getByText("Messages sent in team channels.")).toBeInTheDocument();
    expect(screen.getByText("3 selected")).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Messages" })).toBeChecked();
  });

  it("clears the selection with Clear all and shows a zero count", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 3 of 3" }));
    await user.click(screen.getByRole("button", { name: "Clear all metrics" }));

    expect(portalRouter.search.metrics).toBe("none");
    expect(screen.getByText("0 selected")).toBeInTheDocument();
  });

  it("scopes the table to the person whose name is clicked", async () => {
    render(<MetricsView />);

    await userEvent.click(screen.getByRole("button", { name: "a" }));

    expect(portalRouter.pathname).toBe(`/people/${pid("a")}/team/metrics`);
  });

  it("names the scoped person and clears the scope from that chip", async () => {
    act(() => portalRouter.go(`/people/${pid("a")}/team/metrics`));
    render(<MetricsView />);

    expect(rowHeaders()).toEqual(["a", "c"]);
    await userEvent.click(screen.getByRole("button", { name: "Clear scope a" }));

    expect(portalRouter.pathname).toBe(`/people/${pid("boss")}/team/metrics`);
  });

  it("ranks everyone in scope by a metric when its header is clicked", async () => {
    render(<MetricsView />);

    await userEvent.click(screen.getByRole("button", { name: "Sort by Default branch commits" }));

    expect(rowHeaders()).toEqual(["boss", "c", "b", "a"]);
  });

  it("returns to the manager tree when the sorted metric leaves the table", async () => {
    render(<MetricsView />);
    const tree = rowHeaders();

    await userEvent.click(screen.getByRole("button", { name: "Sort by Default branch commits" }));
    act(() => portalRouter.set({ metrics: "tasks.closed" }));

    expect(rowHeaders()).toEqual(tree);
    expect(screen.getByRole("button", { name: /^(Expand|Collapse) all$/ })).toBeInTheDocument();
  });

  it("opens the records behind a value when it is clicked", async () => {
    const openEvidenceTargets = vi.fn();
    render(
      <EvidenceDialogContext.Provider
        value={{ openEvidence: vi.fn(), openEvidenceTargets, openEvidencePeople: vi.fn() }}
      >
        <MetricsView />
      </EvidenceDialogContext.Provider>,
    );

    await userEvent.click(screen.getByRole("button", { name: "b — Default branch commits: 20" }));

    expect(openEvidenceTargets).toHaveBeenCalledWith(
      [
        expect.objectContaining({
          label: "Default branch commits",
          selection: expect.objectContaining({
            metric_key: "git.default_branch_commits",
            entity: { type: "person", id: pid("b") },
          }),
        }),
      ],
      {
        activeMetricKey: "git.default_branch_commits",
        title: expect.stringMatching(/^Default branch commits · b · 20 · 1 Jul( 2026)? – 31 Jul/),
      },
    );
  });

  it("keeps the comparison shut until two people are picked", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Compare" }));
    await user.click(screen.getByRole("checkbox", { name: "a" }));

    expect(screen.getByRole("button", { name: "Compare (1)" })).toBeDisabled();
  });

  it("compares the people picked in the Compare picker, one row per metric", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await compare(user, ["a", "b"]);

    const table = screen.getByRole("table");
    expect(rowHeaders()).toEqual([
      "Default branch commitsHigher is better",
      "MessagesHigher is better",
    ]);
    expect(
      within(table)
        .getAllByRole("columnheader")
        .map((header) => header.textContent),
    ).toEqual(["Metric", "a", "b"]);
    expect(
      within(within(table).getByRole("row", { name: /Default branch commits/ }))
        .getAllByRole("cell")
        .map((cell) => cell.textContent),
    ).toEqual(["10 −50% vs b", "20 Best"]);
  });

  it("marks the smallest value best when lower is better", async () => {
    mocks.definitions.push(definition("git.pr_cycle_time_h", "PR cycle time"));
    mocks.data.byKey.set(
      "git.pr_cycle_time_h",
      result("git.pr_cycle_time_h", "PR cycle time", [[pid("a"), 10], [pid("b"), 40]], {
        direction: "lower_is_better",
      }),
    );
    const user = userEvent.setup();
    act(() => portalRouter.set({ metrics: `${LINKED},git.pr_cycle_time_h` }));
    render(<MetricsView />);

    await compare(user, ["a", "b"]);

    expect(
      within(within(screen.getByRole("table")).getByRole("row", { name: /PR cycle time/ }))
        .getAllByRole("cell")
        .map((cell) => cell.textContent),
    ).toEqual(["10 Best", "40 +300% vs a"]);
  });

  it("writes the team of the manager two compared people share once, above the table", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await compare(user, ["a", "b"]);

    expect(screen.getByText("boss's team")).toBeInTheDocument();
    expect(screen.getByRole("table")).not.toHaveTextContent("boss's team");
  });

  it("adds a whole team to the comparison in one pick", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Compare" }));
    await user.click(screen.getByRole("checkbox", { name: "a's team" }));
    await user.click(screen.getByRole("button", { name: "Compare (2)" }));

    expect(
      within(screen.getByRole("table"))
        .getAllByRole("columnheader")
        .map((header) => header.textContent),
    ).toEqual(["Metric", "aboss's team", "ca's team"]);
  });

  it("opens the records behind a compared value when it is clicked", async () => {
    const user = userEvent.setup();
    const openEvidenceTargets = vi.fn();
    render(
      <EvidenceDialogContext.Provider
        value={{ openEvidence: vi.fn(), openEvidenceTargets, openEvidencePeople: vi.fn() }}
      >
        <MetricsView />
      </EvidenceDialogContext.Provider>,
    );

    await compare(user, ["a", "b"]);
    await user.click(screen.getByRole("button", { name: "a — Default branch commits: 10" }));

    expect(openEvidenceTargets).toHaveBeenCalledWith(
      [
        expect.objectContaining({
          selection: expect.objectContaining({ entity: { type: "person", id: pid("a") } }),
        }),
      ],
      expect.objectContaining({ title: expect.stringMatching(/^Default branch commits · a · 10 · /) }),
    );
  });

  it("drops a whole team when it is picked again", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Compare" }));
    await user.click(screen.getByRole("checkbox", { name: "a's team" }));
    expect(screen.getByRole("checkbox", { name: "a's team" })).toBeChecked();

    await user.click(screen.getByRole("checkbox", { name: "a's team" }));

    expect(screen.getByRole("checkbox", { name: "a's team" })).not.toBeChecked();
    expect(screen.getByRole("button", { name: "Compare (0)" })).toBeDisabled();
  });

  it("keeps the comparison while new numbers load", async () => {
    const user = userEvent.setup();
    const view = render(<MetricsView />);
    await compare(user, ["a", "b"]);

    mocks.data.isPending = true;
    view.rerender(<MetricsView />);
    expect(screen.getByRole("button", { name: "Exit compare" })).toBeInTheDocument();

    mocks.data.isPending = false;
    view.rerender(<MetricsView />);
    expect(rowHeaders()).toEqual([
      "Default branch commitsHigher is better",
      "MessagesHigher is better",
    ]);
  });

  it("asks only for the viewer when the visible roster holds that person", () => {
    mocks.personId = pid("ada");
    mocks.roster = peopleFromIdentityTree(identityPerson("ada"));
    act(() => portalRouter.go(`/people/${pid("ada")}/team/metrics`));
    render(<MetricsView />);

    expect([...mocks.requestedIds]).toEqual([pid("ada")]);
    expect(rowHeaders()).toEqual(["ada"]);
  });

  it("omits Compare when the visible set holds one person", () => {
    mocks.personId = pid("ada");
    mocks.roster = peopleFromIdentityTree(identityPerson("ada"));
    act(() => portalRouter.go(`/people/${pid("ada")}/team/metrics`));
    render(<MetricsView />);

    expect(screen.queryByRole("button", { name: "Compare" })).not.toBeInTheDocument();
  });

  it("omits Compare on a team link when the visible set holds one person", () => {
    mocks.personId = pid("ada");
    mocks.roster = peopleFromIdentityTree(identityPerson("ada"));
    act(() => portalRouter.go(`/people/${pid("ada")}/team/over-time`));
    render(<MetricsView />);

    expect(screen.queryByRole("button", { name: "Compare" })).not.toBeInTheDocument();
  });

  it("offers Compare when the visible set holds more than one person", () => {
    render(<MetricsView />);

    expect(screen.getByRole("button", { name: "Compare" })).toBeInTheDocument();
  });

  it("does not show the reader under another person's Metrics path", () => {
    mocks.personId = pid("ada");
    mocks.roster = peopleFromIdentityTree(identityPerson("ada"));
    act(() => portalRouter.go(`/people/${pid("boss")}/team/metrics`));
    render(<MetricsView />);

    expect(screen.queryByRole("table")).not.toBeInTheDocument();
    expect(screen.queryByRole("rowheader", { name: "ada" })).not.toBeInTheDocument();
  });

  it("asks for everyone under the scope even with direct reports only on", () => {
    act(() => portalRouter.set({ direct: true }));
    render(<MetricsView />);

    expect([...mocks.requestedIds].sort()).toEqual(
      [pid("boss"), pid("a"), pid("b"), pid("c")].sort(),
    );
  });

  it("puts the picked metrics in the link", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 3 of 3" }));
    await user.click(screen.getByRole("checkbox", { name: "Messages" }));

    expect(portalRouter.search).toMatchObject({ metrics: "git.default_branch_commits,tasks.closed" });
  });

  it("opens on the built-in default metrics when the link names none", () => {
    mocks.definitions.push(definition("git.default_branch_merge_rate", "PR merge rate"));
    act(() => portalRouter.set({ metrics: undefined }));
    render(<MetricsView />);

    expect(mocks.requestedKeys).toEqual(["git.default_branch_merge_rate", "tasks.closed"]);
    expect(screen.getByRole("button", { name: "Metrics: 2 of 4" })).toBeInTheDocument();
  });

  it("shows the default metrics first in each family, under one header per family", () => {
    mocks.definitions.push(definition("git.pr_size", "PR size"));
    act(() => portalRouter.set({ metrics: `${LINKED},git.pr_size` }));
    render(<MetricsView />);

    expect(mocks.requestedKeys).toEqual([
      "git.pr_size",
      "git.default_branch_commits",
      "tasks.closed",
      "collab.messages_sent",
    ]);
    expect(screen.getAllByRole("columnheader", { name: "Development · Git" })).toHaveLength(1);
  });

  it("shows lines added and removed in one Lines column, in KLOC", () => {
    addLineMetrics([[pid("b"), 1500, 200]]);
    act(() => portalRouter.set({ metrics: "git.default_branch_lines" }));
    render(<MetricsView />);

    expect(mocks.requestedKeys).toEqual([
      "git.default_branch_lines_added",
      "git.default_branch_lines_removed",
    ]);
    expect(screen.getByRole("columnheader", { name: /Lines/ })).toHaveTextContent(
      "LinesTotal · KLOC",
    );
    const rowOfB = screen
      .getAllByRole("rowheader")
      .find((cell) => cell.textContent === "b")!
      .closest("tr")!;
    expect(within(rowOfB).getAllByRole("cell").map((cell) => cell.textContent)).toEqual([
      "+1.5 / −0.2",
    ]);
  });

  it("opens the records behind lines added and removed from the Lines column", async () => {
    const openEvidenceTargets = vi.fn();
    addLineMetrics([[pid("b"), 1500, 200]]);
    act(() => portalRouter.set({ metrics: "git.default_branch_lines" }));
    render(
      <EvidenceDialogContext.Provider
        value={{ openEvidence: vi.fn(), openEvidenceTargets, openEvidencePeople: vi.fn() }}
      >
        <MetricsView />
      </EvidenceDialogContext.Provider>,
    );

    await userEvent.click(screen.getByRole("button", { name: "b — Lines: +1.5 / −0.2 KLOC" }));

    expect(openEvidenceTargets).toHaveBeenCalledWith(
      [
        expect.objectContaining({
          label: "Lines added",
          selection: expect.objectContaining({
            metric_key: "git.default_branch_lines_added",
            entity: { type: "person", id: pid("b") },
          }),
        }),
        expect.objectContaining({
          label: "Lines removed",
          selection: expect.objectContaining({
            metric_key: "git.default_branch_lines_removed",
            entity: { type: "person", id: pid("b") },
          }),
        }),
      ],
      { title: expect.stringMatching(/^Lines · b · \+1\.5 \/ −0\.2 KLOC · 1 Jul/) },
    );
  });

  it("shows the Lines figure as one button, not one per part", () => {
    addLineMetrics([[pid("b"), 1500, 200]]);
    act(() => portalRouter.set({ metrics: "git.default_branch_lines" }));
    render(
      <EvidenceDialogContext.Provider
        value={{ openEvidence: vi.fn(), openEvidenceTargets: vi.fn(), openEvidencePeople: vi.fn() }}
      >
        <MetricsView />
      </EvidenceDialogContext.Provider>,
    );
    const rowOfB = screen
      .getAllByRole("rowheader")
      .find((cell) => cell.textContent === "b")!
      .closest("tr")!;

    const [cell] = within(rowOfB).getAllByRole("cell");
    expect(within(cell).getAllByRole("button")).toHaveLength(1);
    expect(within(cell).getByRole("button")).toHaveTextContent("+1.5 / −0.2");
  });

  it("ranks people by lines added plus removed when Lines is sorted", async () => {
    addLineMetrics([
      [pid("a"), 100, 5000],
      [pid("b"), 1500, 200],
    ]);
    act(() => portalRouter.set({ metrics: "git.default_branch_lines" }));
    render(<MetricsView />);

    await userEvent.click(screen.getByRole("button", { name: "Sort by Lines" }));

    expect(rowHeaders()).toEqual(["a", "b", "boss", "c"]);
  });

  it("shows each compared person's Lines figure with its unit, as plain values", async () => {
    const user = userEvent.setup();
    addLineMetrics([
      [pid("a"), 100, 5000],
      [pid("b"), 1500, 200],
    ]);
    act(() => portalRouter.set({ metrics: "git.default_branch_lines" }));
    render(<MetricsView />);

    await compare(user, ["a", "b"]);

    expect(rowHeaders()).toEqual(["LinesNeutral"]);
    expect(
      within(within(screen.getByRole("table")).getByRole("row", { name: /^Lines/ }))
        .getAllByRole("cell")
        .map((cell) => cell.textContent),
    ).toEqual(["+0.1 / −5.0 KLOC", "+1.5 / −0.2 KLOC"]);
  });

  it("offers the Lines column in the picker", async () => {
    const user = userEvent.setup();
    addLineMetrics([]);
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 3 of 6" }));

    expect(screen.getByRole("checkbox", { name: "Lines" })).not.toBeChecked();
  });

  it("opens on the default metrics when the link names no metrics", () => {
    window.localStorage.setItem(
      `insight.choices.${pid("boss")}`,
      JSON.stringify({ pages: { metrics: { metrics: "collab.messages_sent" } } }),
    );
    act(() => portalRouter.set({ metrics: undefined }));
    render(<MetricsView />);

    expect(mocks.requestedKeys).toEqual(["tasks.closed"]);
  });

  it("lets the link's metrics win over the pick saved in this browser", () => {
    window.localStorage.setItem(
      `insight.choices.${pid("boss")}`,
      JSON.stringify({ pages: { metrics: { metrics: "collab.messages_sent" } } }),
    );
    act(() => portalRouter.set({ metrics: "tasks.closed" }));
    render(<MetricsView />);

    expect(mocks.requestedKeys).toEqual(["tasks.closed"]);
  });

  it("opens on the default metrics when the link drops its metrics", () => {
    act(() => portalRouter.set({ metrics: "tasks.closed" }));
    render(<MetricsView />);

    act(() => portalRouter.set({ metrics: undefined }));

    expect(mocks.requestedKeys).toEqual(["tasks.closed"]);
  });

  it("does not save the metrics of a link the reader only opened", () => {
    act(() => portalRouter.set({ metrics: "tasks.closed" }));
    render(<MetricsView />);

    expect(window.localStorage.getItem(`insight.choices.${pid("boss")}`)).toBeNull();
  });

  it("saves the reader's pick in this browser", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 3 of 3" }));
    await user.click(screen.getByRole("checkbox", { name: "Messages" }));

    expect(
      JSON.parse(window.localStorage.getItem(`insight.choices.${pid("boss")}`) ?? "{}"),
    ).toMatchObject({
      pages: { metrics: { metrics: "git.default_branch_commits,tasks.closed" } },
    });
  });

  it("opens on the stand's default metrics when the deploy sets them", () => {
    window.__INSIGHT_CONFIG__ = { metricsView: { defaultMetrics: ["collab.messages_sent"] } };
    act(() => portalRouter.set({ metrics: undefined }));
    render(<MetricsView />);

    expect(mocks.requestedKeys).toEqual(["collab.messages_sent"]);
  });

  it("leaves a personal metric unpicked until the reader picks it", async () => {
    const user = userEvent.setup();
    mocks.definitions.push(
      definition("personal.velocity", "Velocity", { last_observed_date: null }),
    );
    act(() => portalRouter.set({ metrics: undefined }));
    render(<MetricsView />);

    expect(mocks.requestedKeys).not.toContain("personal.velocity");

    await user.click(screen.getByRole("button", { name: "Metrics: 1 of 4" }));
    await user.click(screen.getByRole("checkbox", { name: "Velocity" }));

    expect(mocks.requestedKeys).toContain("personal.velocity");
  });

  it("picks every metric, not only the defaults, on Select all", async () => {
    const user = userEvent.setup();
    act(() => portalRouter.set({ metrics: undefined }));
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 1 of 3" }));
    await user.click(screen.getByRole("button", { name: "Select all metrics" }));

    expect(mocks.requestedKeys).toEqual([
      "tasks.closed",
      "git.default_branch_commits",
      "collab.messages_sent",
    ]);
    expect(portalRouter.search).toMatchObject({
      metrics: "git.default_branch_commits,tasks.closed,collab.messages_sent",
    });
  });

  it("opens on the metrics a link names", () => {
    act(() => portalRouter.set({ metrics: "git.default_branch_commits" }));
    render(<MetricsView />);

    expect(mocks.requestedKeys).toEqual(["git.default_branch_commits"]);
  });

  it("puts a comparison in the link and opens on one a link names", async () => {
    const user = userEvent.setup();
    const first = render(<MetricsView />);
    await compare(user, ["a", "b"]);

    expect(portalRouter.search).toMatchObject({ compare: `${pid("a")},${pid("b")}` });

    first.unmount();
    render(<MetricsView />);
    expect(screen.getByRole("button", { name: "Exit compare" })).toBeInTheDocument();
  });

  it("goes back to the table when the comparison is closed", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await compare(user, ["a", "b"]);
    await user.click(screen.getByRole("button", { name: "Exit compare" }));

    expect(rowHeaders()).toEqual(["boss", "a", "b"]);
  });

  it("downloads the people and metrics on screen as a CSV named after the period", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    const { filename, lines } = await downloadCsv(user);

    expect(filename).toBe("metrics-view_2026-07-01_2026-07-31.csv");
    expect(lines).toEqual([
      ["Person", "Period", "Default branch commits", "Messages"],
      ["boss", PERIOD, "50", ""],
      ["a", PERIOD, "10", "4"],
      ["b", PERIOD, "20", "6"],
    ]);
  });

  it("downloads everyone in the order the sort puts them", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Sort by Default branch commits" }));
    const { lines } = await downloadCsv(user);

    expect(lines.slice(1).map((line) => line[0])).toEqual(["boss", "c", "b", "a"]);
  });

  it("downloads only the people compared", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await compare(user, ["a", "b"]);
    const { lines } = await downloadCsv(user);

    expect(lines).toEqual([
      ["Person", "Period", "Default branch commits", "Messages"],
      ["a", PERIOD, "10", "4"],
      ["b", PERIOD, "20", "6"],
    ]);
  });

  it("leaves out of the download anyone a link compares who is outside the viewer's tree", async () => {
    act(() => portalRouter.set({ compare: `${pid("a")},${pid("stranger")}` }));
    const user = userEvent.setup();
    render(<MetricsView />);

    const { lines } = await downloadCsv(user);

    expect(lines.slice(1).map((line) => line[0])).toEqual(["a"]);
    expect(screen.getByRole("button", { name: "People · 1" })).toBeInTheDocument();
  });

  it("adds each person's role to the download when the page shows one", async () => {
    mocks.roster = peopleFromIdentityTree(
      identityPerson("boss", {}, [
        identityPerson("a", {}, [identityPerson("c")]),
        identityPerson("b", { job_title: "Software Engineer" }),
      ]),
    );
    const user = userEvent.setup();
    render(<MetricsView />);

    const { lines } = await downloadCsv(user);

    expect(lines.map((line) => line.slice(0, 2))).toEqual([
      ["Person", "Role"],
      ["boss", ""],
      ["a", ""],
      ["b", "Software Engineer"],
    ]);
  });

  it("downloads the same table as an Excel workbook", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    const [blob, filename] = await download(user, "Excel (.xlsx)");
    const workbook = new Workbook();
    await workbook.xlsx.load(await blob.arrayBuffer());
    const sheet = workbook.worksheets[0]!;
    const cells = Array.from({ length: sheet.rowCount }, (_, row) =>
      Array.from({ length: 4 }, (_, column) => sheet.getRow(row + 1).getCell(column + 1).value),
    );

    expect(filename).toBe("metrics-view_2026-07-01_2026-07-31.xlsx");
    expect(cells).toEqual([
      ["Person", "Period", "Default branch commits", "Messages"],
      ["boss", PERIOD, 50, null],
      ["a", PERIOD, 10, 4],
      ["b", PERIOD, 20, 6],
    ]);
  });

  it("labels the download menu from the translations", async () => {
    const original = {
      download: i18n.t("common.actions.download"),
      csv: i18n.t("metrics_view.download.csv"),
    };
    i18n.addResourceBundle(
      "en",
      "translation",
      { common: { actions: { download: "Herunterladen" } }, metrics_view: { download: { csv: "CSV-Datei" } } },
      true,
      true,
    );

    try {
      const user = userEvent.setup();
      render(<MetricsView />);

      await user.click(screen.getByRole("button", { name: "Herunterladen" }));

      expect(await screen.findByRole("menuitem", { name: "CSV-Datei" })).toBeInTheDocument();
    } finally {
      i18n.addResourceBundle(
        "en",
        "translation",
        { common: { actions: { download: original.download } }, metrics_view: { download: { csv: original.csv } } },
        true,
        true,
      );
    }
  });

  it("offers no download while no metric is picked", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 3 of 3" }));
    await user.click(screen.getByRole("button", { name: "Clear all metrics" }));
    await user.keyboard("{Escape}");

    expect(screen.getByRole("button", { name: "Download" })).toBeDisabled();
  });

  it("offers no download while the numbers load", () => {
    mocks.data.isPending = true;
    render(<MetricsView />);

    expect(screen.getByRole("button", { name: "Download" })).toBeDisabled();
  });

  it.each(["narrow", "phone"] as const)(
    "leaves the menu to the shell's own drawer on a %s screen",
    (layout) => {
      mocks.layout = layout;
      render(<MetricsView />);

      expect(screen.queryByRole("button", { name: "Show menu" })).not.toBeInTheDocument();
    },
  );

  it("gives the menu back on request", async () => {
    const shown = renderHook(() => useMetricsViewPaneShown());
    render(<MetricsView />);

    await userEvent.click(screen.getByRole("button", { name: "Show menu" }));

    expect(shown.result.current).toBe(true);
    expect(screen.getByRole("button", { name: "Hide menu" })).toBeInTheDocument();
  });

  describe("a team over time", () => {
    const TEAM_A = { change: "2026-10-15", weeks: 2 } as const;

    function openTeamA() {
      portalRouter.go(`/people/${pid("a")}/team/over-time`);
      portalRouter.set(TEAM_A);
    }

    function teamPeriods() {
      mocks.byPeriod.set(
        "2026-10-15",
        new Map([
          [
            "git.default_branch_commits",
            result("git.default_branch_commits", "Default branch commits", [
              [pid("a"), 40],
              [pid("c"), 30],
              [pid("b"), 1000],
            ]),
          ],
        ]),
      );
      mocks.byPeriod.set(
        "2026-10-01",
        new Map([
          [
            "git.default_branch_commits",
            result("git.default_branch_commits", "Default branch commits", [
              [pid("a"), 24],
              [pid("c"), 30],
            ]),
          ],
        ]),
      );
    }

    const teamCells = () =>
      within(within(screen.getByRole("table")).getByRole("row", { name: /^Default branch commits/ }))
        .getAllByRole("cell")
        .map((cell) => cell.textContent);

    it("opens one team from the Compare picker, today's roster in both periods", async () => {
      vi.useFakeTimers({ toFake: ["Date"] });
      vi.setSystemTime(new Date(2026, 10, 28, 12));
      try {
        const user = userEvent.setup();
        render(<MetricsView />);

        await user.click(screen.getByRole("button", { name: "Compare" }));
        await user.click(screen.getByRole("button", { name: "Team over time" }));
        await user.click(screen.getByRole("radio", { name: "a's team" }));
        await user.click(screen.getByRole("button", { name: "Open" }));

        expect(portalRouter.pathname).toBe(`/people/${pid("a")}/team/over-time`);
        expect(portalRouter.search).toMatchObject({
          change: "2026-11-14",
          weeks: 2,
        });
        expect(portalRouter.search.compare).toBeUndefined();
        expect(screen.getByText("a's team · Current roster · 2 people")).toBeInTheDocument();
      } finally {
        vi.useRealTimers();
      }
    });

    it("asks for the team's people once for each period", () => {
      act(() => openTeamA());
      render(<MetricsView />);

      const periods = mocks.requestedPeriods.map(({ ids, from, to }) => ({
        ids: [...ids].sort(),
        from,
        to,
      }));
      const team = [pid("a"), pid("c")].sort();
      expect(periods).toContainEqual({ ids: team, from: "2026-10-15", to: "2026-10-28" });
      expect(periods).toContainEqual({ ids: team, from: "2026-10-01", to: "2026-10-14" });
      expect(periods.every((period) => period.ids.join() === team.join())).toBe(true);
    });

    it("compares the team's totals After and Before the change date", () => {
      teamPeriods();
      act(() => openTeamA());
      render(<MetricsView />);

      expect(
        within(screen.getByRole("table"))
          .getAllByRole("columnheader")
          .map((header) => header.textContent),
      ).toEqual(["Metric", "After · 15–28 Oct", "Before · 1–14 Oct"]);
      expect(teamCells()).toEqual(["70 +30%", "54"]);
    });

    it("shows a personal metric with the team value insight-v3 gives for each period", () => {
      mocks.personal = [personalDefinition(personalMetric())];
      const load = (values: Array<[string, number | null]>) =>
        new Map([["personal.load", result("personal.load", "Support load", values)]]);
      mocks.byPeriod.set("2026-10-15", load([[pid("a"), 10], [pid("c"), 2]]));
      mocks.byPeriod.set("2026-10-01", load([[pid("a"), 8]]));
      mocks.teamByPeriod.set("2026-10-15", new Map([["personal.load", 4]]));
      mocks.teamByPeriod.set("2026-10-01", new Map([["personal.load", 3]]));
      act(() => {
        openTeamA();
        portalRouter.set({ metrics: "personal.load" });
      });
      render(<MetricsView />);

      const cells = within(
        within(screen.getByRole("table")).getByRole("row", { name: /^Support load/ }),
      )
        .getAllByRole("cell")
        .map((cell) => cell.textContent);
      expect(cells).toEqual(["4 +33%", "3"]);
      expect(new Set(mocks.requestedTeams)).toEqual(new Set([pid("a")]));
    });

    it("waits for personal values before it draws the team's table or offers a download", () => {
      mocks.personal = [personalDefinition(personalMetric())];
      teamPeriods();
      mocks.data.personalPending = new Set(["personal.load"]);
      act(() => {
        openTeamA();
        portalRouter.set({ metrics: "git.default_branch_commits,personal.load" });
      });
      render(<MetricsView />);

      expect(screen.queryByRole("table")).not.toBeInTheDocument();
      expect(screen.getByRole("status", { name: "Loading" })).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Download" })).toBeDisabled();
    });

    it("puts the Compare button first and Exit compare and Download last", () => {
      act(() => openTeamA());
      render(<MetricsView />);

      const order = [
        screen.getByRole("button", { name: "Compare" }),
        screen.getByText("a's team · Current roster · 2 people"),
        screen.getByRole("button", { name: "Exit compare" }),
        screen.getByRole("button", { name: "Download" }),
      ];
      for (const [earlier, later] of order.slice(0, -1).map((node, index) => [node, order[index + 1]!])) {
        expect(earlier!.compareDocumentPosition(later!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      }
    });

    it("moves the change date to the day clicked in the side panel", async () => {
      act(() => openTeamA());
      const user = userEvent.setup();
      render(<MetricsView />);

      expect(screen.getByRole("heading", { name: "Change date · 15 Oct" })).toBeInTheDocument();
      await user.click(screen.getByRole("button", { name: /October 8th, 2026/ }));

      expect(portalRouter.pathname).toBe(`/people/${pid("a")}/team/over-time`);
      expect(portalRouter.search).toMatchObject({ change: "2026-10-08", weeks: 2 });
    });

    it("sets the weeks on each side from the side panel", async () => {
      act(() => openTeamA());
      const user = userEvent.setup();
      render(<MetricsView />);

      await user.click(screen.getByRole("button", { name: "4 weeks" }));

      expect(portalRouter.search).toMatchObject({ change: "2026-10-15", weeks: 4 });
      expect(
        within(screen.getByRole("table"))
          .getAllByRole("columnheader")
          .map((header) => header.textContent),
      ).toEqual(["Metric", "After · 15 Oct – 11 Nov", "Before · 17 Sept – 14 Oct"]);
    });

    it("clears the team, the change date and the weeks from the link on Exit compare", async () => {
      act(() => openTeamA());
      const user = userEvent.setup();
      render(<MetricsView />);

      await user.click(screen.getByRole("button", { name: "Exit compare" }));

      expect(portalRouter.pathname).toBe(`/people/${pid("a")}/team/metrics`);
      expect(portalRouter.search.change).toBeUndefined();
      expect(portalRouter.search.weeks).toBeUndefined();
      expect(rowHeaders()).toEqual(["a", "c"]);
    });

    it("leaves Team over time when the path team is outside the visible tree", () => {
      act(() => {
        portalRouter.go(`/people/${pid("stranger")}/team/over-time`);
        portalRouter.set(TEAM_A);
      });
      render(<MetricsView />);

      expect(portalRouter.pathname).toBe(`/people/${pid("stranger")}/team/metrics`);
      expect(portalRouter.navigations.at(-1)).toMatchObject({ replace: true });
    });

    it.each([
      ["loads", "rosterPending"],
      ["fails to load", "rosterError"],
    ] as const)("keeps the team in the link while the org tree %s", (_case, flag) => {
      mocks[flag] = true;
      mocks.roster = [];
      act(() => openTeamA());
      render(<MetricsView />);

      expect(portalRouter.search).toMatchObject(TEAM_A);
    });

    it("leaves the team for a comparison of people picked in the Compare picker", async () => {
      act(() => openTeamA());
      const user = userEvent.setup();
      render(<MetricsView />);

      await user.click(screen.getByRole("button", { name: "Compare" }));
      await user.click(screen.getByRole("button", { name: "People and teams" }));
      await user.click(screen.getByRole("checkbox", { name: "a" }));
      await user.click(screen.getByRole("checkbox", { name: "c" }));
      await user.click(screen.getByRole("button", { name: "Compare (2)" }));

      expect(portalRouter.search).toMatchObject({ compare: `${pid("a")},${pid("c")}` });
      expect(screen.getByText("Comparing a and c")).toBeInTheDocument();
    });

    it("sums the team's lines added and removed apart in each period, in one Lines row", () => {
      mocks.definitions.push(
        definition("git.default_branch_lines_added", "Lines added", { unit: "lines" }),
        definition("git.default_branch_lines_removed", "Lines removed", { unit: "lines" }),
      );
      const lines = (added: Array<[string, number]>, removed: Array<[string, number]>) =>
        new Map([
          [
            "git.default_branch_lines_added",
            result("git.default_branch_lines_added", "Lines added", added, { unit: "lines" }),
          ],
          [
            "git.default_branch_lines_removed",
            result("git.default_branch_lines_removed", "Lines removed", removed, {
              unit: "lines",
            }),
          ],
        ]);
      mocks.byPeriod.set("2026-10-15", lines([[pid("a"), 1500], [pid("c"), 900]], [[pid("a"), 200]]));
      mocks.byPeriod.set("2026-10-01", lines([[pid("a"), 300]], [[pid("c"), 100]]));
      act(() => {
        openTeamA();
        portalRouter.set({ metrics: "git.default_branch_lines" });
      });
      render(<MetricsView />);

      expect(mocks.requestedKeys).toEqual([
        "git.default_branch_lines_added",
        "git.default_branch_lines_removed",
      ]);
      expect(
        within(within(screen.getByRole("table")).getByRole("row", { name: /^Lines/ }))
          .getAllByRole("cell")
          .map((cell) => cell.textContent),
      ).toEqual(["+2.4 / −0.2 KLOC", "+0.3 / −0.1 KLOC"]);
    });

    it("downloads the table on screen, one row per metric", async () => {
      teamPeriods();
      act(() => openTeamA());
      const user = userEvent.setup();
      render(<MetricsView />);

      const { filename, lines } = await downloadCsv(user);

      expect(filename).toBe("metrics-view_team_2026-10-01_2026-10-28.csv");
      expect(lines).toEqual([
        ["Metric", "After · 2026-10-15 – 2026-10-28", "Before · 2026-10-01 – 2026-10-14"],
        ["Default branch commits", "70", "54"],
      ]);
    });
  });
});

function personalMetric(over: Partial<PersonalMetric> = {}): PersonalMetric {
  return {
    id: "load",
    label: "Support load",
    unit: "tickets",
    format: "number",
    direction: "higher_is_better",
    description: "Tickets handled by the person",
    calculation: "avg",
    shared_by: { person_id: pid("a"), name: "Ada", at: "2026-01-02T03:04:05.000Z" },
    ...over,
  };
}

function cellsOf(name: string) {
  const row = screen
    .getAllByRole("rowheader")
    .find((header) => header.textContent === name)!
    .closest("tr")!;
  return within(row)
    .getAllByRole("cell")
    .map((cell) => cell.textContent);
}

describe("MetricsView personal metrics", () => {
  beforeEach(() => {
    mocks.personal = [personalDefinition(personalMetric())];
    act(() => portalRouter.set({ metrics: `${LINKED},personal.load` }));
    mocks.data.byKey.set(
      "personal.load",
      result(
        "personal.load",
        "Support load",
        [
          [pid("boss"), 1],
          [pid("a"), 3],
          [pid("b"), 5],
        ],
        { unit: "tickets", format: "decimal" },
      ),
    );
  });

  it("the picker groups personal metrics under Custom metrics", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 4 of 4" }));

    const group = screen.getByRole("heading", { name: "Custom metrics" }).closest("section")!;
    expect(within(group).getAllByRole("checkbox")).toHaveLength(1);
    expect(within(group).getByRole("checkbox", { name: "Support load" })).toBeChecked();
    expect(screen.getByRole("tab", { name: /Custom metrics/ })).toBeInTheDocument();
  });

  it("drops a personal metric the reader unticks", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 4 of 4" }));
    await user.click(screen.getByRole("checkbox", { name: "Support load" }));

    expect(mocks.requestedKeys).not.toContain("personal.load");
    expect(portalRouter.search.metrics).toBe(
      "git.default_branch_commits,tasks.closed,collab.messages_sent",
    );
  });

  it("keeps a picked personal metric through the link", async () => {
    const id = "01a20f0f-6804-7378-a097-828d2908237a";
    mocks.personal = [personalDefinition(personalMetric({ id }))];
    act(() => portalRouter.set({ metrics: `${LINKED},personal.${id}` }));
    const user = userEvent.setup();
    const first = render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "Metrics: 4 of 4" }));
    await user.click(screen.getByRole("checkbox", { name: "Messages" }));
    first.unmount();
    act(() => portalRouter.set(validateMetricsViewSearch({ ...portalRouter.search })));
    render(<MetricsView />);

    expect(new Set(mocks.requestedKeys)).toEqual(
      new Set(["tasks.closed", "git.default_branch_commits", `personal.${id}`]),
    );
    expect(screen.getByRole("button", { name: "Metrics: 3 of 4" })).toBeInTheDocument();
  });

  it("shows a personal column under Custom metrics, with its calculation and unit", () => {
    render(<MetricsView />);

    expect(screen.getByRole("columnheader", { name: "Custom metrics" })).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: /Support load/ })).toHaveTextContent(
      "Support loadAverage · tickets",
    );
    expect(cellsOf("b")).toEqual(["20", "6", "5"]);
  });

  it("shows the description and who shared a personal metric in its header's info", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "About Support load" }));

    expect(await screen.findByText("Tickets handled by the person")).toBeInTheDocument();
    expect(screen.getByText("Shared by Ada, 2 Jan 2026")).toBeInTheDocument();
  });

  it("says in a personal metric's info which way is better", async () => {
    mocks.personal = [personalDefinition(personalMetric({ direction: "lower_is_better" }))];
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "About Support load" }));

    expect(await screen.findByText("Lower is better")).toBeInTheDocument();
  });

  it("leaves Shared by out of the info of a metric nobody shared", async () => {
    mocks.personal = [personalDefinition(personalMetric({ shared_by: null }))];
    const user = userEvent.setup();
    render(<MetricsView />);

    await user.click(screen.getByRole("button", { name: "About Support load" }));

    expect(await screen.findByText("Tickets handled by the person")).toBeInTheDocument();
    expect(screen.queryByText(/Shared by/)).not.toBeInTheDocument();
  });

  it("ranks everyone in scope by a personal metric when its header is clicked", async () => {
    render(<MetricsView />);

    await userEvent.click(screen.getByRole("button", { name: "Sort by Support load" }));

    expect(rowHeaders()).toEqual(["b", "a", "boss", "c"]);
  });

  it("a personal cell opens its records", async () => {
    mocks.fetchPersonalRecords.mockResolvedValue({
      columns: [
        { key: "author", label: "Author", type: "string", sortable: false, percent: false, exact: false },
      ],
      rows: [{ values: { author: "Ethan Okafor" } }],
      next_cursor: null,
    });
    const user = userEvent.setup();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MetricsView />
      </QueryClientProvider>,
    );

    await user.click(screen.getByRole("button", { name: /^b — Support load: 5/ }));

    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "Support load · b" })).toBeInTheDocument();
    expect(await within(dialog).findByText("Ethan Okafor")).toBeInTheDocument();
    expect(within(dialog).getByText("5")).toBeInTheDocument();
    expect(mocks.fetchPersonalRecords).toHaveBeenCalledWith(
      "load",
      expect.objectContaining({ person_id: pid("b") }),
    );
  });

  it("a compared personal value opens its records", async () => {
    mocks.fetchPersonalRecords.mockResolvedValue({
      columns: [
        { key: "author", label: "Author", type: "string", sortable: false, percent: false, exact: false },
      ],
      rows: [{ values: { author: "Ethan Okafor" } }],
      next_cursor: null,
    });
    const user = userEvent.setup();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MetricsView />
      </QueryClientProvider>,
    );

    await compare(user, ["a", "b"]);
    await user.click(screen.getByRole("button", { name: /^b — Support load: 5/ }));

    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "Support load · b" })).toBeInTheDocument();
    expect(await within(dialog).findByText("Ethan Okafor")).toBeInTheDocument();
    expect(mocks.fetchPersonalRecords).toHaveBeenCalledWith(
      "load",
      expect.objectContaining({ person_id: pid("b") }),
    );
  });

  it("leaves a personal cell with no value unclickable", () => {
    mocks.data.byKey.set(
      "personal.load",
      result(
        "personal.load",
        "Support load",
        [
          [pid("a"), null],
          [pid("b"), 5],
        ],
        { unit: "tickets", format: "decimal" },
      ),
    );
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MetricsView />
      </QueryClientProvider>,
    );

    expect(screen.getByRole("button", { name: /^b — Support load: 5/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^a — Support load/ })).not.toBeInTheDocument();
  });

  it("leaves a loading personal metric out of a comparison and keeps the built-in rows", async () => {
    mocks.data.personalPending = new Set(["personal.load"]);
    mocks.data.byKey.set(
      "personal.load",
      result("personal.load", "Support load", [], { period: undefined }),
    );
    const user = userEvent.setup();
    render(<MetricsView />);

    await compare(user, ["a", "b"]);

    expect(rowHeaders()).toEqual([
      "Default branch commitsHigher is better",
      "MessagesHigher is better",
    ]);
  });

  it("keeps a comparison's built-in values when a personal metric fails", async () => {
    mocks.data.personalFailed = new Set(["personal.load"]);
    mocks.data.byKey.set(
      "personal.load",
      result("personal.load", "Support load", [], { period: undefined }),
    );
    const user = userEvent.setup();
    render(<MetricsView />);

    await compare(user, ["a", "b"]);

    const table = screen.getByRole("table");
    const cells = (name: RegExp) =>
      within(within(table).getByRole("row", { name }))
        .getAllByRole("cell")
        .map((cell) => cell.textContent);
    expect(cells(/^Default branch commits/)).toEqual(["10 −50% vs b", "20 Best"]);
    expect(cells(/^Support load/)).toEqual(["—", "—"]);
  });

  it("downloads a personal column like a built-in one", async () => {
    const user = userEvent.setup();
    render(<MetricsView />);

    const { lines } = await downloadCsv(user);

    expect(lines[0]).toEqual([
      "Person",
      "Period",
      "Default branch commits",
      "Messages",
      "Support load (tickets)",
    ]);
    expect(lines.find((line) => line[0] === "b")).toEqual(["b", PERIOD, "20", "6", "5"]);
  });

  it("marks only the failed personal column as not loaded and keeps the other values", () => {
    mocks.personal = [
      personalDefinition(personalMetric()),
      personalDefinition(personalMetric({ id: "focus", label: "Focus hours" })),
    ];
    act(() => portalRouter.set({ metrics: `${LINKED},personal.load,personal.focus` }));
    mocks.data.personalFailed = new Set(["personal.focus"]);
    mocks.data.byKey.set(
      "personal.focus",
      result("personal.focus", "Focus hours", [], { period: undefined }),
    );
    render(<MetricsView />);

    expect(screen.getByRole("columnheader", { name: /Focus hours/ })).toHaveTextContent(
      "Could not load",
    );
    expect(screen.getByRole("columnheader", { name: /Support load/ })).not.toHaveTextContent(
      "Could not load",
    );
    expect(screen.getByRole("columnheader", { name: /Default branch commits/ })).not.toHaveTextContent(
      "Could not load",
    );
    expect(cellsOf("b")).toEqual(["20", "6", "5", "—"]);
  });

  it("shows the built-in values while a personal column loads", () => {
    mocks.data.personalPending = new Set(["personal.load"]);
    mocks.data.byKey.set(
      "personal.load",
      result("personal.load", "Support load", [], { period: undefined }),
    );
    render(<MetricsView />);

    expect(cellsOf("b")).toEqual(["20", "6", ""]);
    expect(screen.getByRole("columnheader", { name: /Support load/ })).toHaveTextContent(
      "Loading",
    );
    expect(screen.getByRole("columnheader", { name: /Default branch commits/ })).not.toHaveTextContent(
      "Loading",
    );
  });

  it("offers no download while a personal column loads", () => {
    mocks.data.personalPending = new Set(["personal.load"]);
    render(<MetricsView />);

    expect(screen.getByRole("button", { name: "Download" })).toBeDisabled();
  });

  it("opens on a personal metric the stand lists as a default", () => {
    window.__INSIGHT_CONFIG__ = {
      metricsView: { defaultMetrics: ["personal.load", "collab.messages_sent"] },
    };
    act(() => portalRouter.set({ metrics: undefined }));
    render(<MetricsView />);

    expect(new Set(mocks.requestedKeys)).toEqual(new Set(["personal.load", "collab.messages_sent"]));
  });

  it.each(["personalCatalogPending", "personalCatalogError"] as const)(
    "keeps a linked personal metric in the URL while the personal catalog has no answer: %s",
    (state) => {
      const linked = "collab.messages_sent,personal.load";
      act(() => portalRouter.set({ metrics: linked }));
      mocks[state] = true;
      const { rerender } = render(<MetricsView />);

      expect(portalRouter.search.metrics).toBe(linked);

      mocks[state] = false;
      rerender(<MetricsView />);
      expect(mocks.requestedKeys).toContain("personal.load");
    },
  );

  it("keeps the built-in metrics when the personal catalog fails", () => {
    mocks.personalCatalogError = true;
    render(<MetricsView />);

    expect(screen.getByRole("button", { name: "Metrics: 3 of 3" })).toBeInTheDocument();
    expect(cellsOf("b")).toEqual(["20", "6"]);
  });
});
