// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});

import { portalRouter } from "@/test/portal-router";
import { encodePathValue } from "@/lib/portal/path-value";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render as rtlRender, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { NormalizedMetricResult } from "@/lib/metrics/collection";
import { setPortalShowPlanned } from "@/lib/portal/portal-store";
import {
  identityPerson,
  peopleFromIdentityTree,
  pid,
} from "@/test/identity";
import type { IdentityPerson } from "@/types/insight";

const mocks = vi.hoisted(() => ({
  personId: null as string | null,
  isAdmin: false,
  unattributed: new Map<string, number | null>(),
  unattributedPending: false,
  unattributedAnchors: [] as Array<string | null>,
  tree: undefined as IdentityPerson | undefined,
  roster: [] as import("@/api/identity-client").PeopleListItem[],
  grid: {
    byKey: new Map<string, NormalizedMetricResult>(),
    previousByKey: new Map<string, NormalizedMetricResult>(),
    isPending: false,
    isFetching: false,
    isError: false,
    refetch: vi.fn(),
  },
  requested: [] as Array<{
    metrics: Array<{
      key: string;
      filters?: Array<{ dimension: string; values: string[] }>;
      views: unknown[];
    }>;
  }>,
  definitions: [] as unknown[],
  dateRange: { from: "2026-07-20", to: "2026-07-26" },
  collections: {} as Partial<
    Record<
      CollectionKind,
      {
        byKey: Map<string, NormalizedMetricResult>;
        isPending: boolean;
        isError: boolean;
        refetch: () => void;
      }
    >
  >,
}));

type CollectionKind = "trend" | "breakdown" | "histogram" | "rollup" | "hours";

vi.mock("@/auth", () => ({
  useViewer: () => ({ email: "boss@x", personId: mocks.personId }),
}));
vi.mock("@/queries/ic-dashboard", () => ({
  useIcPerson: () => ({
    data: mocks.tree,
    isPending: false,
    isLoading: false,
    isError: false,
    refetch: vi.fn(),
  }),
}));
vi.mock("@/queries/identity-me", () => ({
  useIsAdmin: () => ({
    isAdmin: mocks.isAdmin,
    isPending: false,
    isError: false,
    retry: () => {},
  }),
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
  useMemberGridData: () => mocks.grid,
}));
vi.mock("@/queries/metric-results", () => ({
  useMetricCollection: (collection: (typeof mocks.requested)[number]) => {
    mocks.requested.push(collection);
    const kind = collectionKind(collection);
    return (kind && mocks.collections[kind]) ?? emptyCollection();
  },
  useUnattributedShares: (_keys: readonly string[], anchor: string | null) => {
    mocks.unattributedAnchors.push(anchor);
    return {
      byKey: anchor ? mocks.unattributed : new Map(),
      isPending: anchor !== null && mocks.unattributedPending,
      isError: false,
      refetch: () => {},
    };
  },
}));
vi.mock("@/queries/metric-definitions", async (orig) => ({
  ...(await orig<Record<string, unknown>>()),
  useMetricDefinitionsResponse: () => ({
    data: { metrics: mocks.definitions },
    isPending: false,
  }),
}));
vi.mock("@/hooks/use-portal-period", () => ({
  usePortalPeriod: () => ({
    period: "week",
    dateRange: mocks.dateRange,
  }),
}));
vi.mock("@/components/portal/section-trend", () => ({
  SectionTrend: ({
    title,
    series,
    data,
  }: {
    title: string;
    series: unknown[];
    data: Array<{ date: string }>;
  }) => (
    <div
      data-testid="section-trend"
      data-title={title}
      data-series={JSON.stringify(series ?? []).length}
      data-dates={JSON.stringify(data.map((p) => p.date))}
    />
  ),
}));
vi.mock("@/components/widgets/dashboard/explain-with-ai", () => ({
  ExplainWithAi: () => null,
}));
vi.mock("@/components/portal/trend-drilldown-dialog", () => ({
  TrendDrilldownDialog: ({ state }: { state: unknown }) =>
    state ? (
      <div data-testid="drilldown" data-state={JSON.stringify(state)} />
    ) : null,
}));


import { EvidenceDialogContext } from "@/components/metric-evidence-context";
import type { LensConfig } from "@/lib/portal/lens-configs";
import { DomainLensView } from "./domain-lens-view";

function collectionKind(
  collection: (typeof mocks.requested)[number]
): CollectionKind | null {
  const view = collection.metrics[0]?.views[0] as
    | { view: string; dimensions?: string[] }
    | undefined;
  switch (view?.view) {
    case "timeseries":
      return view.dimensions ? "hours" : "trend";
    case "breakdown":
    case "histogram":
    case "rollup":
      return view.view;
    default:
      return null;
  }
}

function emptyCollection() {
  return {
    byKey: new Map<string, NormalizedMetricResult>(),
    previousByKey: null,
    isPending: false,
    isFetching: false,
    isError: false,
    refetch: vi.fn(),
  };
}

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
    period: {
      view: "period",
      values: period.map(([entity_id, value]) => ({ entity_id, value })),
    },
    peer: {
      view: "peer",
      values: period.map(([entity_id, value]) => ({ entity_id, target_value: value })),
    },
    ...over,
  } as unknown as NormalizedMetricResult;
}

const person = (
  label: string,
  over: Partial<IdentityPerson> = {},
  subordinates: IdentityPerson[] = [],
): IdentityPerson => identityPerson(label, over, subordinates);


const LABELS = ["a", "b", "c", "d"];
const IDS = LABELS.map(pid);

function seedHappyOrg() {
  mocks.personId = pid("boss");
  mocks.tree = person("boss", {}, LABELS.map((l) => person(l)));
  mocks.roster = peopleFromIdentityTree(mocks.tree);
  mocks.grid.byKey = new Map([
    ["t.commits", metric("t.commits", [[pid("a"), 10], [pid("b"), 20], [pid("c"), 30], [pid("d"), 40]], { short_label: "Commits", unit: "commits" })],
  ]);
  mocks.grid.previousByKey = new Map([
    ["t.commits", metric("t.commits", [[pid("a"), 20], [pid("b"), 40], [pid("c"), 60], [pid("d"), 80]])],
  ]);
  mocks.collections = {};
}

const HEADLINE_CONFIG: LensConfig = {
  title: "Dev · Test",
  tagline: "test lens",
  sections: [{ kind: "headline", metrics: ["t.commits"] }],
};

function render(ui: ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return rtlRender(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

beforeEach(() => {
  mocks.requested = [];
  mocks.isAdmin = false;
  mocks.unattributed = new Map();
  mocks.unattributedPending = false;
  mocks.unattributedAnchors = [];
  mocks.dateRange = { from: "2026-07-20", to: "2026-07-26" };
  seedHappyOrg();
  mocks.grid.isPending = false;
  mocks.grid.isError = false;
  act(() => {
    portalRouter.set({ slice: undefined });
    portalRouter.go("/explore/dev/repositories");
    portalRouter.set({ scope: undefined, direct: false });
    setPortalShowPlanned(true);
  });
});

afterEach(() => vi.clearAllMocks());

describe("headline (rules 1–2: per-capita + PoP delta)", () => {
  it("keeps metric values when Home supplies the page heading", () => {
    render(<DomainLensView config={HEADLINE_CONFIG} embedded />);
    expect(screen.queryByRole("heading", { level: 1 })).toBeNull();
    expect(screen.getByText("25 commits")).toBeInTheDocument();
    expect(screen.getByText("-50%")).toBeInTheDocument();
  });

  it("identifies the headline comparison and explains missing history", () => {
    render(<DomainLensView config={HEADLINE_CONFIG} embedded />);
    expect(screen.getByText("Per person")).toBeInTheDocument();
    expect(screen.getByTitle("Compared with previous period")).toHaveTextContent("-50%");
  });

  it.each([
    ["the full label by default", undefined, "Commits that landed", "Commits"],
    ["the short label when the section asks for it", "short" as const, "Commits", "Commits that landed"],
  ])("heads a card with %s", (_case, labelSource, shown, absent) => {
    mocks.grid.byKey = new Map([
      [
        "t.commits",
        metric("t.commits", [[pid("a"), 10], [pid("b"), 20], [pid("c"), 30], [pid("d"), 40]], {
          label: "Commits that landed",
          short_label: "Commits",
          unit: "commits",
        }),
      ],
    ]);
    render(
      <DomainLensView
        config={{ ...HEADLINE_CONFIG, sections: [{ kind: "headline", metrics: ["t.commits"], labelSource }] }}
        embedded
      />,
    );
    expect(screen.getByText(shown, { exact: true }), _case).toBeInTheDocument();
    expect(screen.queryByText(absent, { exact: true, ignore: "script, style, .sr-only" }), _case).toBeNull();
  });

  it("does not silently omit unavailable headline comparisons", () => {
    mocks.grid.previousByKey = new Map();
    render(<DomainLensView config={HEADLINE_CONFIG} embedded />);
    expect(screen.getByText("No comparison")).toHaveAttribute("title", "Previous period data is unavailable or zero");
  });

  it("leads with the per-person figure and keeps the team total in its caption", () => {
    render(<DomainLensView config={HEADLINE_CONFIG} />);
    expect(screen.getByText("25 commits")).toBeInTheDocument();
    expect(screen.getByText("average of 4 active people")).toBeInTheDocument();
    expect(screen.getByText("100 total")).toBeInTheDocument();
    expect(screen.getByText(/5 people · test lens/)).toBeInTheDocument();
  });

  it("divides by ACTIVE people only — zeros don't dilute the denominator", () => {
    mocks.grid.byKey = new Map([
      ["t.commits", metric("t.commits", [[pid("a"), 0], [pid("b"), 0], [pid("c"), 30], [pid("d"), 70]], { short_label: "Commits", unit: "commits" })],
    ]);
    mocks.grid.previousByKey = new Map();
    render(<DomainLensView config={HEADLINE_CONFIG} />);
    expect(screen.getByText("50 commits")).toBeInTheDocument();
    expect(screen.getByText("average of 2 active people")).toBeInTheDocument();
    expect(screen.getByText("100 total")).toBeInTheDocument();
  });

  it("compares per-person figures, not team totals", () => {
    mocks.grid.byKey = new Map([
      ["t.commits", metric("t.commits", IDS.map((id) => [id, 10] as [string, number]), { unit: "commits" })],
    ]);
    mocks.grid.previousByKey = new Map([
      ["t.commits", metric("t.commits", [[pid("a"), 20], [pid("b"), 20], [pid("c"), 0], [pid("d"), 0]])],
    ]);
    render(<DomainLensView config={HEADLINE_CONFIG} />);
    expect(screen.getByText("10 commits")).toBeInTheDocument();
    expect(screen.getByTitle("Compared with previous period")).toHaveTextContent("-50%");
  });

  it("reads a non-additive metric as the median across the people who report it", () => {
    mocks.grid.byKey = new Map([
      ["t.commits", metric("t.commits", [[pid("a"), 1], [pid("b"), 2], [pid("c"), 9]], { computation: "median", unit: "h" } as Partial<NormalizedMetricResult>)],
    ]);
    render(<DomainLensView config={HEADLINE_CONFIG} />);
    expect(screen.getByText("2 h")).toBeInTheDocument();
    expect(screen.getByText("median of 3 people")).toBeInTheDocument();
  });

  it("says there was no activity rather than averaging over nobody", () => {
    mocks.grid.byKey = new Map([
      ["t.commits", metric("t.commits", IDS.map((id) => [id, 0] as [string, number]), { unit: "commits" })],
    ]);
    render(<DomainLensView config={HEADLINE_CONFIG} />);
    expect(screen.getByText("no activity")).toBeInTheDocument();
  });
});

describe("headline: the organisation's unattributed share", () => {
  const UNATTRIBUTED_CONFIG: LensConfig = {
    ...HEADLINE_CONFIG,
    sections: [{ kind: "headline", metrics: ["t.commits"], unattributed: true }],
  };

  it("sets the work no person reaches beside the team total, not inside it", () => {
    mocks.isAdmin = true;
    mocks.unattributed = new Map([["t.commits", 7]]);
    render(<DomainLensView config={UNATTRIBUTED_CONFIG} />);

    expect(screen.getByText("25 commits")).toBeInTheDocument();
    expect(screen.getByText("100 total")).toBeInTheDocument();
    expect(screen.getByText("+ 7 unattributed")).toBeInTheDocument();
    expect(screen.getByText("107 in all")).toBeInTheDocument();
  });

  it("keeps the lens and the card when only work nobody reached exists", () => {
    mocks.isAdmin = true;
    mocks.grid.byKey = new Map([
      ["t.commits", metric("t.commits", [], { short_label: "Commits", unit: "commits" })],
    ]);
    mocks.grid.previousByKey = new Map();
    mocks.unattributed = new Map([["t.commits", 7]]);
    render(<DomainLensView config={UNATTRIBUTED_CONFIG} />);

    expect(screen.getByText("7 commits")).toBeInTheDocument();
    expect(screen.getByText("all unattributed · no person reached")).toBeInTheDocument();
    expect(screen.queryByText(/active people|total$/)).toBeNull();
    expect(screen.queryByText("Per person")).toBeNull();
  });

  it("opens no roster records from a card that shows only the share", () => {
    mocks.isAdmin = true;
    mocks.grid.byKey = new Map([
      [
        "t.commits",
        metric("t.commits", [], {
          short_label: "Commits",
          unit: "commits",
          drilldown: { granularity: ["event"] },
          selection: {
            metric_key: "t.commits",
            entity: { type: "person", ids: IDS },
            period: { from: "2026-01-01", to: "2026-01-31" },
            filters: [],
          },
        }),
      ],
    ]);
    mocks.grid.previousByKey = new Map();
    mocks.unattributed = new Map([["t.commits", 7]]);
    render(
      <EvidenceDialogContext.Provider
        value={{ openEvidence: vi.fn(), openEvidenceTargets: vi.fn(), openEvidencePeople: vi.fn() }}
      >
        <DomainLensView config={UNATTRIBUTED_CONFIG} />
      </EvidenceDialogContext.Provider>
    );

    expect(screen.getByText("7 commits")).toBeInTheDocument();
    expect(document.querySelector('[aria-haspopup="dialog"]')).toBeNull();
  });

  it("waits for the share before calling a source unconnected", () => {
    mocks.isAdmin = true;
    mocks.grid.byKey = new Map([
      ["t.commits", metric("t.commits", [], { short_label: "Commits", unit: "commits" })],
    ]);
    mocks.grid.previousByKey = new Map();
    mocks.unattributedPending = true;
    render(<DomainLensView config={{ ...UNATTRIBUTED_CONFIG, notIngested: "not wired" }} />);

    expect(screen.queryByText("not wired")).toBeNull();
  });

  it.each([
    ["a viewer the org-chart policy refuses it to", () => {}],
    [
      "a subtree smaller than the organisation",
      () => {
        mocks.isAdmin = true;
        act(() => portalRouter.set({ scope: pid("a"), direct: false }));
      },
    ],
  ])("asks for no share for %s", (_name, arrange) => {
    arrange();
    mocks.unattributed = new Map([["t.commits", 7]]);
    render(<DomainLensView config={UNATTRIBUTED_CONFIG} />);

    expect(mocks.unattributedAnchors.every((anchor) => anchor === null)).toBe(true);
    expect(screen.queryByText(/unattributed/)).toBeNull();
  });
});

describe("headline cards open the people behind them", () => {
  const openEvidenceTargets = vi.fn();
  const openEvidence = vi.fn();
  const openEvidencePeople = vi.fn();

  function drawWithEvidence(config: LensConfig = HEADLINE_CONFIG) {
    return render(
      <EvidenceDialogContext.Provider
        value={{ openEvidence, openEvidenceTargets, openEvidencePeople }}
      >
        <DomainLensView config={config} />
      </EvidenceDialogContext.Provider>
    );
  }

  function drillable(key: string, values: Array<[string, number]>, over: Partial<NormalizedMetricResult> = {}) {
    return metric(key, values, {
      unit: "commits",
      drilldown: { granularity: ["event"] },
      selection: {
        metric_key: key,
        entity: { type: "person", ids: IDS },
        period: { from: "2026-07-20", to: "2026-07-26" },
        filters: [],
      },
      ...over,
    } as Partial<NormalizedMetricResult>);
  }

  it("lists every person with a value, busiest first, each a step from their records", async () => {
    const user = userEvent.setup();
    mocks.grid.byKey = new Map([
      ["t.commits", drillable("t.commits", [[pid("a"), 10], [pid("b"), 0], [pid("c"), 30], [pid("d"), 20]])],
    ]);
    drawWithEvidence();

    await user.click(screen.getByRole("button", { name: /t.commits/ }));

    expect(openEvidenceTargets).not.toHaveBeenCalled();
    expect(openEvidencePeople).toHaveBeenCalledTimes(1);
    const [view] = openEvidencePeople.mock.calls[0]!;
    expect(view.title).toBe("t.commits · 20 commits per active person");
    expect(view.rows.map((row: { entityId: string }) => row.entityId)).toEqual([
      pid("c"), pid("d"), pid("a"), pid("b"),
    ]);
    expect(view.rows[0].target.selection.entity).toEqual({ type: "person", id: pid("c") });
  });

  it("drills a line count into the commits that carry it", async () => {
    const user = userEvent.setup();
    mocks.grid.byKey = new Map([
      ["git.lines_added", metric("git.lines_added", [[pid("a"), 100]], { unit: "lines" })],
      ["git.commits", drillable("git.commits", [[pid("a"), 4]])],
    ]);
    drawWithEvidence({ ...HEADLINE_CONFIG, sections: [{ kind: "headline", metrics: ["git.lines_added"] }] });

    await user.click(screen.getByRole("button", { name: /git.lines_added/ }));

    const [view] = openEvidencePeople.mock.calls[0]!;
    expect(view.rows[0].value).toBe(100);
    expect(view.rows[0].target.selection.metric_key).toBe("git.commits");
  });

  it("still lists the people of a metric whose records cannot be read", async () => {
    const user = userEvent.setup();
    drawWithEvidence();

    await user.click(screen.getByRole("button", { name: /Commits|t.commits/ }));

    const [view] = openEvidencePeople.mock.calls[0]!;
    expect(view.rows).toHaveLength(4);
    expect(view.rows.every((row: { target: unknown }) => row.target === null)).toBe(true);
    expect(view.allRecords).toBeNull();
  });
});

describe("rule 6: honest not-ingested gate", () => {
  it("renders the family not-ingested note when nothing was ever observed", () => {
    mocks.grid.byKey = new Map([
      ["t.commits", metric("t.commits", IDS.map((id) => [id, 0]), {
        peer: { view: "peer", values: [] },
      } as never)],
    ]);
    mocks.grid.previousByKey = new Map();
    render(
      <DomainLensView
        config={{ ...HEADLINE_CONFIG, notIngested: "Git source isn't wired for this org yet." }}
      />,
    );
    expect(screen.getByText("Git source isn't wired for this org yet.")).toBeInTheDocument();
    expect(screen.queryByText(/active people/)).not.toBeInTheDocument();
  });
});

describe("one person instead of the org scope", () => {
  it("names the reader rather than counting the org scope", () => {
    seedHappyOrg();
    mocks.definitions = [
      {
        metric_key: "t.commits",
        is_enabled: true,
        schema_status: "ok",
        schema_error_code: null,
        last_observed_date: "2026-07-26",
      },
    ];
    render(
      <DomainLensView
        config={{
          title: "T",
          tagline: "yours",
          sections: [{ kind: "headline", metrics: ["t.commits"] }],
        }}
        personId={pid("a")}
      />,
    );

    expect(screen.getByText(/^yours$/)).toBeInTheDocument();
    expect(screen.queryByText(/people ·/)).toBeNull();
  });

  it.each([
    ["a connected source the person did nothing in", "2026-07-26", false],
    ["a source nothing feeds", null, true],
  ] as const)(
    "says the source is unconnected only for %s",
    (_case, lastObserved, claimsUnconnected) => {
      seedHappyOrg();
      mocks.definitions = [
        {
          metric_key: "t.commits",
          is_enabled: true,
          schema_status: "ok",
          schema_error_code: null,
          last_observed_date: lastObserved,
        },
      ];
      render(
        <DomainLensView
          config={{
            title: "T",
            sections: [{ kind: "headline", metrics: ["t.commits"] }],
          }}
          personId={pid("idle")}
        />,
      );

      expect(
        screen.queryByText(/not connected yet/) !== null,
        `case: ${_case}`,
      ).toBe(claimsUnconnected);
    },
  );
});

describe("org-scope gates", () => {
  it("shows the empty-roster label instead of a fabricated dashboard", () => {
    mocks.tree = undefined;
    mocks.roster = [];
    render(<DomainLensView config={HEADLINE_CONFIG} />);
    expect(screen.getByText(/No people in the current scope/)).toBeInTheDocument();
  });

  it("counts the lead with their reports, as the People roster does", () => {
    mocks.tree = person("boss", {}, [person("a")]);
    mocks.roster = peopleFromIdentityTree(mocks.tree);
    render(<DomainLensView config={HEADLINE_CONFIG} />);
    expect(screen.getByText(/2 people · test lens/)).toBeInTheDocument();
  });

  it("surfaces a grid failure as retryable error", () => {
    mocks.grid.isError = true;
    render(<DomainLensView config={HEADLINE_CONFIG} />);
    expect(screen.getByRole("button", { name: /retry/i })).toBeInTheDocument();
  });
});

describe("stat-tiles (medians, never sums)", () => {
  it("renders the cohort median for ratio metrics under a section title", () => {
    mocks.grid.byKey.set(
      "t.cycle",
      metric("t.cycle", [[pid("a"), 10], [pid("b"), 20], [pid("c"), 30], [pid("d"), 40]], {
        computation: "avg",
        label: "PR cycle",
        format: "float",
      } as never),
    );
    render(
      <DomainLensView
        config={{
          title: "T",
          sections: [{ kind: "stat-tiles", title: "Flow health", metrics: ["t.cycle"] }],
        }}
      />,
    );
    expect(screen.getByText("Flow health")).toBeInTheDocument();
    expect(screen.getByText("25")).toBeInTheDocument();
    expect(screen.getByText(/median \/ person/)).toBeInTheDocument();
  });
});

describe("aggregate sections open the people behind them", () => {
  const openEvidenceTargets = vi.fn();
  const openEvidence = vi.fn();
  const openEvidencePeople = vi.fn();

  function seedSpread({ drillable }: { drillable: boolean }) {
    const evidence = drillable
      ? {
          drilldown: { granularity: ["event"] },
          selection: {
            metric_key: "t.commits",
            entity: { type: "person", ids: IDS },
            period: { from: "2026-07-20", to: "2026-07-26" },
            filters: [],
          },
        }
      : {};
    mocks.grid.byKey = new Map([
      [
        "t.commits",
        metric(
          "t.commits",
          [
            [pid("a"), 1],
            [pid("b"), 2],
            [pid("c"), 3],
            [pid("d"), 9],
          ],
          {
            label: "Commits",
            short_label: "Commits",
            unit: "commits",
            ...evidence,
          } as Partial<NormalizedMetricResult>
        ),
      ],
    ]);
    mocks.grid.previousByKey = new Map();
  }

  function drawWithEvidence(config: LensConfig) {
    return render(
      <EvidenceDialogContext.Provider
        value={{ openEvidence, openEvidenceTargets, openEvidencePeople }}
      >
        <DomainLensView config={config} />
      </EvidenceDialogContext.Provider>
    );
  }

  const SPREAD_CONFIG: LensConfig = {
    title: "T",
    sections: [
      {
        kind: "distribution",
        metric: "t.commits",
        title: "Spread",
        caption: "spread",
        unitLabel: "commits per person",
      },
    ],
  };

  const CONCENTRATION_CONFIG: LensConfig = {
    title: "T",
    sections: [
      { kind: "concentration", metrics: ["t.commits"], framing: "bus-factor" },
    ],
  };

  it("opens a band's own people, with the values the bars were drawn from", async () => {
    const user = userEvent.setup();
    seedSpread({ drillable: true });
    drawWithEvidence(SPREAD_CONFIG);

    await user.click(screen.getByRole("button", { name: /^8–9 commits/ }));

    expect(openEvidencePeople).toHaveBeenCalledTimes(1);
    const [view] = openEvidencePeople.mock.calls[0]!;
    expect(view.title).toContain("8–9 commits per person");
    expect(view.rows.map((row: { entityId: string }) => row.entityId)).toEqual([
      pid("d"),
    ]);
    expect(view.rows[0].value).toBe(9);
    expect(view.rows[0].name).toBe("d");
    expect(view.rows[0].personId).toBe(pid("d"));
    expect(view.allRecords.selection.entity).toEqual({
      type: "persons",
      ids: [pid("d")],
    });
  });

  it("lists the people of a metric whose records cannot be read", async () => {
    const user = userEvent.setup();
    seedSpread({ drillable: false });
    drawWithEvidence(SPREAD_CONFIG);

    await user.click(screen.getByRole("button", { name: /^8–9 commits/ }));

    const [view] = openEvidencePeople.mock.calls[0]!;
    expect(view.rows[0].target).toBeNull();
    expect(view.allRecords).toBeNull();
  });

  it("opens the busiest tenth from the concentration card, ranked", async () => {
    const user = userEvent.setup();
    seedSpread({ drillable: true });
    drawWithEvidence(CONCENTRATION_CONFIG);

    await user.click(screen.getByRole("button", { name: /carried by/ }));

    const [view] = openEvidencePeople.mock.calls[0]!;
    expect(view.title).toContain("busiest 1 of 4");
    expect(view.rows.map((row: { value: number }) => row.value)).toEqual([9]);
  });

  const CONTRIBUTORS_CONFIG: LensConfig = {
    title: "T",
    sections: [{ kind: "contributors", metric: "t.commits", title: "Per person" }],
  };

  it("opens one person's own records from their bar", async () => {
    const user = userEvent.setup();
    seedSpread({ drillable: true });
    drawWithEvidence(CONTRIBUTORS_CONFIG);

    await user.click(
      screen.getByRole("button", { name: "Open the records behind d" })
    );

    expect(openEvidence).toHaveBeenCalledTimes(1);
    const [selection, label] = openEvidence.mock.calls[0]!;
    expect(selection.entity).toEqual({ type: "person", id: pid("d") });
    expect(label).toBe("Commits · d");
  });

  it("leaves a person's bar inert when the metric's records cannot be read", () => {
    seedSpread({ drillable: false });
    drawWithEvidence(CONTRIBUTORS_CONFIG);

    expect(
      screen.queryByRole("button", { name: /Open the records behind/ })
    ).not.toBeInTheDocument();
  });
});

describe("concentration names the busiest tenth on the card", () => {
  function seedRoster(size: number) {
    const labels = Array.from({ length: size }, (_, i) => `p${String(i).padStart(2, "0")}`);
    mocks.tree = person("boss", {}, labels.map((l) => person(l)));
    mocks.roster = peopleFromIdentityTree(mocks.tree);
    mocks.grid.byKey = new Map([
      [
        "t.commits",
        metric(
          "t.commits",
          labels.map((l, i) => [pid(l), i + 1] as [string, number]),
          { short_label: "Commits" }
        ),
      ],
    ]);
    mocks.grid.previousByKey = new Map();
  }

  const config: LensConfig = {
    title: "T",
    sections: [{ kind: "concentration", metrics: ["t.commits"], framing: "bus-factor" }],
  };

  it("lists the busiest people by name, busiest first", () => {
    seedRoster(20);
    render(<DomainLensView config={config} />);

    expect(screen.getByText("p19, p18")).toBeInTheDocument();
  });

  it("names five and counts the rest when the busiest tenth is larger", () => {
    seedRoster(60);
    render(<DomainLensView config={config} />);

    expect(screen.getByText("p59, p58, p57, p56, p55 +1 more")).toBeInTheDocument();
  });
});

describe("distribution (rule 4: integer 1/2/5 bins, self-suppressing)", () => {
  it("suppresses a degenerate single-bin distribution entirely", () => {
    mocks.grid.byKey = new Map([
      ["t.commits", metric("t.commits", [[pid("a"), 5], [pid("b"), 5], [pid("c"), 5], [pid("d"), 5]], { short_label: "Commits" })],
    ]);
    render(
      <DomainLensView
        config={{
          title: "T",
          sections: [
            { kind: "headline", metrics: ["t.commits"] },
            { kind: "distribution", metric: "t.commits", title: "Spread", caption: "spread", unitLabel: "commits per person" },
          ],
        }}
      />,
    );
    expect(screen.queryByText("Spread")).not.toBeInTheDocument();
  });
});

describe("concentration (rule 5: top-decile share with framing)", () => {
  it("frames git concentration as bus-factor risk with the share and count", () => {
    render(
      <DomainLensView
        config={{
          title: "T",
          sections: [{ kind: "concentration", metrics: ["t.commits"], framing: "bus-factor" }],
        }}
      />,
    );
    expect(screen.getByText("40%")).toBeInTheDocument();
    expect(screen.getByText(/carried by the busiest 1 of 4/)).toBeInTheDocument();
    expect(screen.getByText(/continuity risk/)).toBeInTheDocument();
  });

  it("frames collaboration concentration as load balance, not risk", () => {
    render(
      <DomainLensView
        config={{
          title: "T",
          sections: [{ kind: "concentration", metrics: ["t.commits"], framing: "load-balance" }],
        }}
      />,
    );
    expect(screen.queryByText(/continuity risk/)).not.toBeInTheDocument();
    expect(screen.getByText(/load/i)).toBeInTheDocument();
  });
});

describe("composition (rule 7: only real server dimensions)", () => {
  it("renders breakdown bars with shares from the composition query", () => {
    const comp = emptyCollection();
    comp.byKey.set("t.commits", {
      ...metric("t.commits", []),
      breakdown: {
        view: "breakdown",
        values: IDS.flatMap((id) => [
          { entity_id: id, dimensions: [{ key: "category", value: "docs" }], value: 30 },
          { entity_id: id, dimensions: [{ key: "category", value: "code" }], value: 10 },
        ]),
      },
    } as never);
    mocks.collections = { breakdown: comp };
    render(
      <DomainLensView
        config={{
          title: "T",
          sections: [
            { kind: "headline", metrics: ["t.commits"] },
            { kind: "composition", metric: "t.commits", dimension: "category", title: "Lines by category" },
          ],
        }}
      />,
    );
    expect(screen.getByText("Lines by category")).toBeInTheDocument();
    expect(screen.getByText("docs")).toBeInTheDocument();
    expect(screen.getByText(/75%/)).toBeInTheDocument();
  });

  it("explains a derived dimension under the bars, not above them", () => {
    const comp = emptyCollection();
    comp.byKey.set("t.commits", {
      ...metric("t.commits", []),
      breakdown: {
        view: "breakdown",
        values: IDS.flatMap((id) => [
          { entity_id: id, dimensions: [{ key: "category", value: "docs" }], value: 30 },
          { entity_id: id, dimensions: [{ key: "category", value: "code" }], value: 10 },
        ]),
      },
    } as never);
    mocks.collections = { breakdown: comp };
    render(
      <DomainLensView
        config={{
          title: "T",
          sections: [
            { kind: "headline", metrics: ["t.commits"] },
            {
              kind: "composition",
              metric: "t.commits",
              dimension: "category",
              title: "Lines by category",
              notes: ["First rule that matches wins.", "Code — everything else."],
            },
          ],
        }}
      />,
    );
    expect(
      screen.getByText("First rule that matches wins."),
    ).toBeInTheDocument();
    expect(screen.getByText("Code — everything else.")).toBeInTheDocument();
  });

  it("opens the records the clicked bar stands for, filtered to it", async () => {
    const user = userEvent.setup();
    const openEvidenceTargets = vi.fn();
    const comp = emptyCollection();
    comp.byKey.set("t.commits", {
      ...metric("t.commits", []),
      breakdown: {
        view: "breakdown",
        values: IDS.flatMap((id) => [
          {
            entity_id: id,
            dimensions: [
              { key: "repository", value: "src:acme/api", label: "acme/api" },
              {
                key: "branch_scope",
                value: "default",
                label: "Default branch",
              },
            ],
            value: 30,
          },
          {
            entity_id: id,
            dimensions: [
              { key: "repository", value: "src:acme/web", label: "acme/web" },
              {
                key: "branch_scope",
                value: "non_default",
                label: "Other branches",
              },
            ],
            value: 10,
          },
        ]),
      },
    } as never);
    mocks.collections = { breakdown: comp };
    mocks.grid.byKey = new Map([
      [
        "t.commits",
        metric(
          "t.commits",
          IDS.map((id) => [id, 10] as [string, number]),
          {
            label: "Commits",
            drilldown: { granularity: ["event"] },
            selection: {
              metric_key: "t.commits",
              entity: { type: "person", ids: IDS },
              period: { from: "2026-07-20", to: "2026-07-26" },
              filters: [],
            },
          } as Partial<NormalizedMetricResult>
        ),
      ],
    ]);

    render(
      <EvidenceDialogContext.Provider
        value={{
          openEvidence: vi.fn(),
          openEvidenceTargets,
          openEvidencePeople: vi.fn(),
        }}
      >
        <DomainLensView
          config={{
            title: "T",
            sections: [
              {
                kind: "composition",
                metric: "t.commits",
                dimension: "repository",
                splitBy: "branch_scope",
                title: "Lines by repository",
              },
            ],
          }}
        />
      </EvidenceDialogContext.Provider>
    );

    await user.click(
      screen.getByRole("button", { name: /acme\/api · Default branch/ })
    );

    expect(openEvidenceTargets).toHaveBeenCalledTimes(1);
    const [targets] = openEvidenceTargets.mock.calls[0]!;
    expect(targets[0].selection.filters).toEqual([
      { dimension: "repository", values: ["src:acme/api"] },
      { dimension: "branch_scope", values: ["default"] },
    ]);
    expect(targets[0].selection.display_dimensions).toEqual([
      "branch_scope",
      "repository",
    ]);
  });

  it("leaves a segment the response never named inert", async () => {
    const openEvidenceTargets = vi.fn();
    const comp = emptyCollection();
    comp.byKey.set("t.commits", {
      ...metric("t.commits", []),
      breakdown: {
        view: "breakdown",
        values: IDS.flatMap((id) => [
          {
            entity_id: id,
            dimensions: [
              { key: "repository", value: "src:acme/api", label: "acme/api" },
              { key: "branch_scope", value: "default", label: "Default branch" },
            ],
            value: 30,
          },
          {
            entity_id: id,
            dimensions: [
              { key: "repository", value: "src:acme/web", label: "acme/web" },
            ],
            value: 10,
          },
        ]),
      },
    } as never);
    mocks.collections = { breakdown: comp };
    mocks.grid.byKey = new Map([
      [
        "t.commits",
        metric("t.commits", IDS.map((id) => [id, 10] as [string, number]), {
          label: "Commits",
          drilldown: { granularity: ["event"] },
          selection: {
            metric_key: "t.commits",
            entity: { type: "person", ids: IDS },
            period: { from: "2026-07-20", to: "2026-07-26" },
            filters: [],
          },
        } as Partial<NormalizedMetricResult>),
      ],
    ]);

    render(
      <EvidenceDialogContext.Provider
        value={{
          openEvidence: vi.fn(),
          openEvidenceTargets,
          openEvidencePeople: vi.fn(),
        }}
      >
        <DomainLensView
          config={{
            title: "T",
            sections: [
              {
                kind: "composition",
                metric: "t.commits",
                dimension: "repository",
                splitBy: "branch_scope",
                title: "Lines by repository",
              },
            ],
          }}
        />
      </EvidenceDialogContext.Provider>,
    );

    expect(
      screen.getByRole("button", { name: /acme\/api · Default branch/ }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /acme\/web · unsplit/ }),
    ).not.toBeInTheDocument();
  });

  describe("a line count, whose records are its commits", () => {
    afterEach(() => {
      mocks.definitions = [];
    });

    function drillable(key: string, label: string) {
      return metric(key, IDS.map((id) => [id, 10] as [string, number]), {
        label,
        drilldown: { granularity: ["event"] },
        selection: {
          metric_key: key,
          entity: { type: "person", ids: IDS },
          period: { from: "2026-07-20", to: "2026-07-26" },
          filters: [],
        },
      } as Partial<NormalizedMetricResult>);
    }

    function openBarOf(
      dimension: string,
      value: string,
      label: string,
      { commitsReadable = true } = {},
    ) {
      const openEvidenceTargets = vi.fn();
      const comp = emptyCollection();
      comp.byKey.set("git.lines_added", {
        ...metric("git.lines_added", []),
        breakdown: {
          view: "breakdown",
          values: IDS.flatMap((id) => [
            { entity_id: id, dimensions: [{ key: dimension, value, label }], value: 30 },
            { entity_id: id, dimensions: [{ key: dimension, value: "other", label: "Other" }], value: 10 },
          ]),
        },
      } as never);
      mocks.collections = { breakdown: comp };
      mocks.grid.byKey = new Map([
        ["git.lines_added", drillable("git.lines_added", "Lines added")],
        ...(commitsReadable
          ? [["git.commits", drillable("git.commits", "Commits")] as const]
          : []),
      ]);
      mocks.definitions = [
        {
          metric_key: "git.lines_added",
          dimensions: ["branch_scope", "category", "change_type", "file_extension", "project", "repository", "source"],
        },
        {
          metric_key: "git.commits",
          dimensions: ["branch_scope", "hour_block", "project", "repository", "source"],
        },
      ];

      render(
        <EvidenceDialogContext.Provider
          value={{
            openEvidence: vi.fn(),
            openEvidenceTargets,
            openEvidencePeople: vi.fn(),
          }}
        >
          <DomainLensView
            config={{
              title: "T",
              sections: [
                { kind: "composition", metric: "git.lines_added", dimension, title: "Lines" },
              ],
            }}
          />
        </EvidenceDialogContext.Provider>,
      );
      return openEvidenceTargets;
    }

    it("opens its own records when the commits cannot carry the clicked category", async () => {
      const user = userEvent.setup();
      const openEvidenceTargets = openBarOf("category", "docs", "Documentation");

      await user.click(
        screen.getByRole("button", { name: "Open the records behind Documentation" }),
      );

      expect(openEvidenceTargets).toHaveBeenCalledTimes(1);
      const [targets] = openEvidenceTargets.mock.calls[0]!;
      expect(targets[0].label).toBe("Lines added");
      expect(targets[0].selection.metric_key).toBe("git.lines_added");
      expect(targets[0].selection.filters).toEqual([
        { dimension: "category", values: ["docs"] },
      ]);
    });

    it("opens a category bar when only its own records can be read", async () => {
      const user = userEvent.setup();
      const openEvidenceTargets = openBarOf("category", "docs", "Documentation", {
        commitsReadable: false,
      });

      await user.click(
        screen.getByRole("button", { name: "Open the records behind Documentation" }),
      );

      expect(openEvidenceTargets).toHaveBeenCalledTimes(1);
      const [targets] = openEvidenceTargets.mock.calls[0]!;
      expect(targets[0].selection.metric_key).toBe("git.lines_added");
    });

    it("opens the commits behind it when they carry the clicked dimension", async () => {
      const user = userEvent.setup();
      const openEvidenceTargets = openBarOf("repository", "src:acme/api", "acme/api");

      await user.click(
        screen.getByRole("button", { name: "Open the records behind acme/api" }),
      );

      expect(openEvidenceTargets).toHaveBeenCalledTimes(1);
      const [targets] = openEvidenceTargets.mock.calls[0]!;
      expect(targets[0].label).toBe("Commits");
      expect(targets[0].selection.metric_key).toBe("git.commits");
      expect(targets[0].selection.filters).toEqual([
        { dimension: "repository", values: ["src:acme/api"] },
      ]);
    });
  });

  it("leaves the bars inert when the carrier's records cannot be read", () => {
    const comp = emptyCollection();
    comp.byKey.set("t.commits", {
      ...metric("t.commits", []),
      breakdown: {
        view: "breakdown",
        values: IDS.flatMap((id) => [
          {
            entity_id: id,
            dimensions: [{ key: "category", value: "docs" }],
            value: 30,
          },
          {
            entity_id: id,
            dimensions: [{ key: "category", value: "code" }],
            value: 10,
          },
        ]),
      },
    } as never);
    mocks.collections = { breakdown: comp };
    render(
      <DomainLensView
        config={{
          title: "T",
          sections: [
            {
              kind: "composition",
              metric: "t.commits",
              dimension: "category",
              title: "By category",
            },
          ],
        }}
      />
    );

    expect(
      screen.queryByRole("button", { name: /Open the records behind/ })
    ).not.toBeInTheDocument();
  });

  it("shows a retryable error card when the breakdown request fails", () => {
    const comp = emptyCollection();
    comp.isError = true;
    mocks.collections = { breakdown: comp };
    render(
      <DomainLensView
        config={{
          title: "T",
          sections: [
            { kind: "headline", metrics: ["t.commits"] },
            { kind: "composition", metric: "t.commits", dimension: "category", title: "Lines by category" },
          ],
        }}
      />,
    );
    expect(screen.getByText(/unable to load/i)).toBeInTheDocument();
  });
});

describe("participation (rule 8 variant: N of M active)", () => {
  it("counts members with a non-zero value and shows the share", () => {
    mocks.grid.byKey.set(
      "t.active",
      metric("t.active", [[pid("a"), 3], [pid("b"), 0], [pid("c"), 2], [pid("d"), 0]], { label: "Active days" }),
    );
    render(
      <DomainLensView
        config={{
          title: "T",
          sections: [
            { kind: "participation", metrics: ["t.active"], title: "AI adoption", noun: "People using AI" },
          ],
        }}
      />,
    );
    expect(screen.getByText("People using AI")).toBeInTheDocument();
    expect(screen.getByText("2 of 5")).toBeInTheDocument();
    expect(screen.getByText(/40% of the team/)).toBeInTheDocument();
  });
});

describe("by-unit auto-section (rule 7: slice cohorts inside scope)", () => {
  const CONFIG: LensConfig = {
    title: "T",
    sections: [{ kind: "headline", metrics: ["t.commits"] }],
  };

  function seedSliced() {
    const labels = ["a1", "a2", "a3", "a4", "b1", "b2", "b3", "b4"];
    mocks.tree = person("boss", {}, labels.map((l) =>
      person(l, { division: l.startsWith("a") ? "R&D" : "Sales" } as never),
    ));
    mocks.roster = peopleFromIdentityTree(mocks.tree);
    mocks.grid.byKey = new Map([
      ["t.commits", metric("t.commits", labels.map((l) => [pid(l), l.startsWith("a") ? 10 : 30]), { short_label: "Commits" })],
    ]);
    mocks.grid.previousByKey = new Map();
  }

  it("renders per-active-person unit bars when a slice is active", () => {
    seedSliced();
    act(() => portalRouter.set({ slice: "division" }));
    render(<DomainLensView config={CONFIG} />);
    expect(screen.getByText(/by Division/)).toBeInTheDocument();
    expect(screen.getByText(/R&D · 4/)).toBeInTheDocument();
    expect(screen.getByText(/Sales · 4/)).toBeInTheDocument();
  });

  it("stays silent without a slice", () => {
    seedSliced();
    render(<DomainLensView config={CONFIG} />);
    expect(screen.queryByText(/by Division/)).not.toBeInTheDocument();
  });

  it("explains itself when units are too small to compare (never silent)", () => {
    act(() => portalRouter.set({ slice: "division" }));
    render(<DomainLensView config={CONFIG} />);
    expect(screen.getByText(/Nothing to compare at this grouping/)).toBeInTheDocument();
  });
});

describe("direction-cards / attention sections", () => {
  it("renders attention rows for cohort outliers, named and linked (O3)", () => {
    const labels = ["m1", "m2", "m3", "m4", "m5", "m6", "m7", "z"];
    mocks.tree = person("boss", {}, labels.map((l) => person(l)));
    mocks.roster = peopleFromIdentityTree(mocks.tree);
    mocks.grid.byKey = new Map([
      ["t.commits", metric("t.commits", labels.map((l) => [pid(l), l === "z" ? 0 : 10]), { label: "Commits" })],
    ]);
    mocks.grid.previousByKey = new Map();
    render(
      <DomainLensView
        config={{
          title: "T",
          sections: [{ kind: "attention", metrics: ["t.commits"], max: 8 }],
        }}
      />,
    );
    expect(screen.getByText(/1 of 9 people stands out this period/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Commits\s*1 person/ }));
    expect(screen.getByText("z")).toBeInTheDocument();
    expect(screen.getByText(/no commits/)).toBeInTheDocument();
  });

  it("compares a direction card's per-person figure, not the team total", () => {
    mocks.grid.byKey = new Map([
      ["git.default_branch_prs_merged", metric("git.default_branch_prs_merged", IDS.map((id) => [id, 10] as [string, number]))],
    ]);
    mocks.grid.previousByKey = new Map([
      ["git.default_branch_prs_merged", metric("git.default_branch_prs_merged", [[pid("a"), 20], [pid("b"), 20], [pid("c"), 0], [pid("d"), 0]])],
    ]);
    render(
      <DomainLensView
        config={{ title: "T", sections: [{ kind: "direction-cards", variant: "compact" }] }}
      />,
    );
    expect(screen.getByText("10")).toBeInTheDocument();
    expect(screen.getByTitle("Compared with previous period")).toHaveTextContent("-50%");
  });
});

const TREND_CONFIG: LensConfig = {
  title: "Dev · Test",
  sections: [
    { kind: "trend", metrics: ["t.commits"], activeContributorsFor: "t.commits" },
  ],
};

function timeseries(
  key: string,
  byEntity: Record<string, Array<[string, number | null]>>,
): NormalizedMetricResult {
  return {
    metric_key: key,
    label: key,
    unit: null,
    computation: "sum",
    format: "integer",
    direction: "higher_is_better",
    timeseries: {
      view: "timeseries",
      bucket: "day",
      series: Object.entries(byEntity).map(([entity_id, points]) => ({
        entity_id,
        points: points.map(([bucket_start, value]) => ({ bucket_start, value })),
      })),
    },
  } as unknown as NormalizedMetricResult;
}

function trendWorld() {
  const trend = emptyCollection();
  trend.byKey = new Map([
    [
      "t.commits",
      timeseries("t.commits", {
        [pid("a")]: [
          ["2026-07-20", 3],
          ["2026-07-21", 4],
        ],
        [pid("b")]: [
          ["2026-07-20", 0],
          ["2026-07-21", 3],
        ],
      }),
    ],
  ]);
  mocks.collections = { trend };
}

function openedDrilldown(): {
  metricKey: string | null;
  members: Array<{ person_id: string; name: string }>;
  breakdown: Array<{ date: string; total: number; contributors: string[] }>;
} {
  const node = screen.getByTestId("drilldown");
  return JSON.parse(node.getAttribute("data-state") ?? "{}");
}

describe("trend section", () => {
  it("charts each trend measure on its own card, plus the derived contributors", () => {
    trendWorld();
    render(<DomainLensView config={TREND_CONFIG} />);

    expect(
      screen.getByRole("button", { name: "Open Commits details" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", {
        name: "Open Active contributors · Commits details",
      }),
    ).toBeInTheDocument();
  });

  it("drills a measure into its own catalog metric", async () => {
    trendWorld();
    render(<DomainLensView config={TREND_CONFIG} />);

    await userEvent.click(
      screen.getByRole("button", { name: "Open Commits details" }),
    );

    const state = openedDrilldown();
    expect(state.metricKey).toBe("t.commits");
    expect(state.members.map((m) => m.name).length).toBe(5);
    expect(state.breakdown.map((b) => b.total)).toEqual([3, 7]);
  });

  it("drills the derived card into periods only, having no records of its own", async () => {
    trendWorld();
    render(<DomainLensView config={TREND_CONFIG} />);

    await userEvent.click(
      screen.getByRole("button", {
        name: "Open Active contributors · Commits details",
      }),
    );

    const state = openedDrilldown();
    expect(state.metricKey).toBeNull();
    expect(state.breakdown.map((b) => b.contributors)).toEqual([
      ["a"],
      ["a", "b"],
    ]);
  });
});

describe("trend lines hold only buckets the range covers whole", () => {
  function seedLargeOrg() {
    const labels = ["a", "b", ...Array.from({ length: 97 }, (_, i) => `p${i}`)];
    mocks.tree = person("boss", {}, labels.map((l) => person(l)));
    mocks.roster = peopleFromIdentityTree(mocks.tree);
  }

  function trendOver(buckets: readonly string[]) {
    const trend = emptyCollection();
    trend.byKey = new Map([
      [
        "t.commits",
        timeseries("t.commits", {
          [pid("a")]: buckets.map((b) => [b, 3]),
          [pid("b")]: buckets.map((b) => [b, 2]),
        }),
      ],
    ]);
    mocks.collections = { trend };
  }

  function plottedDates(): Record<string, string[]> {
    return Object.fromEntries(
      screen
        .getAllByTestId("section-trend")
        .map((node) => [
          node.getAttribute("data-title"),
          JSON.parse(node.getAttribute("data-dates") ?? "[]"),
        ]),
    );
  }

  const CONFIG: LensConfig = {
    title: "T",
    sections: [
      { kind: "trend", metrics: ["t.commits"], activeContributorsFor: "t.commits" },
      { kind: "participation", metrics: ["t.commits"], title: "Adoption", noun: "People committing" },
    ],
  };

  it.each([
    {
      period: "a quarter starting and ending mid-week",
      range: { from: "2026-08-04", to: "2026-11-03" },
      bucket: "week",
      buckets: ["2026-08-03", "2026-08-10", "2026-10-26", "2026-11-02"],
      plotted: ["2026-08-10", "2026-10-26"],
    },
    {
      period: "a quarter running Monday to Sunday",
      range: { from: "2026-08-03", to: "2026-11-01" },
      bucket: "week",
      buckets: ["2026-08-03", "2026-08-10", "2026-10-26"],
      plotted: ["2026-08-03", "2026-08-10", "2026-10-26"],
    },
    {
      period: "a year starting and ending mid-month",
      range: { from: "2025-11-04", to: "2026-11-03" },
      bucket: "month",
      buckets: ["2025-11-01", "2025-12-01", "2026-10-01", "2026-11-01"],
      plotted: ["2025-12-01", "2026-10-01"],
    },
    {
      period: "a year from the first of a month to the last of one",
      range: { from: "2025-11-01", to: "2026-10-31" },
      bucket: "month",
      buckets: ["2025-11-01", "2025-12-01", "2026-09-01", "2026-10-01"],
      plotted: ["2025-11-01", "2025-12-01", "2026-09-01", "2026-10-01"],
    },
    {
      period: "a week ending yesterday",
      range: { from: "2026-07-20", to: "2026-07-26" },
      bucket: "day",
      buckets: ["2026-07-20", "2026-07-25", "2026-07-26"],
      plotted: ["2026-07-20", "2026-07-25", "2026-07-26"],
    },
  ])(
    "$period plots only the $bucket buckets it holds whole",
    async ({ range, bucket, buckets, plotted }) => {
      mocks.dateRange = range;
      seedLargeOrg();
      trendOver(buckets);
      render(<DomainLensView config={CONFIG} />);

      const trendRequest = mocks.requested.find(
        (collection) => collectionKind(collection) === "trend"
      );
      expect(trendRequest?.metrics[0]?.views).toEqual([
        { view: "timeseries", bucket },
      ]);
      expect(plottedDates(), `plotted buckets for ${range.from}..${range.to}`).toEqual({
        Commits: plotted,
        "Active contributors · Commits": plotted,
        "Active people over time": plotted,
      });

      await userEvent.click(
        screen.getByRole("button", { name: "Open Commits details" }),
      );
      expect(openedDrilldown().breakdown.map((b) => b.date)).toEqual(plotted);
    },
  );
});

describe("dimension-table (rollup: one row per dimension value)", () => {
  const TABLE_CONFIG: LensConfig = {
    title: "T",
    sections: [
      { kind: "headline", metrics: ["t.commits"] },
      {
        kind: "dimension-table",
        title: "Repositories ranked",
        dimension: "repository",
        noun: "repositories",
        limit: 2,
        metrics: ["t.commits", "t.cycle"],
      },
    ],
  };

  function rollup(
    key: string,
    values: Array<[string, string, number, number]>,
    over: Partial<NormalizedMetricResult> = {},
  ): NormalizedMetricResult {
    return {
      ...metric(key, []),
      ...over,
      rollup: {
        view: "rollup",
        dimensions: ["repository"],
        values: values.map(([value, label, v, persons]) => ({
          dimensions: [{ key: "repository", value, label }],
          value: v,
          contributing_entity_count: persons,
        })),
      },
    } as never;
  }

  it("ranks rows by the first metric, joins columns and folds the tail into a remainder", () => {
    const table = emptyCollection();
    table.byKey.set(
      "t.commits",
      rollup("t.commits", [
        ["r1", "org/one", 40, 3],
        ["r2", "org/two", 60, 2],
        ["r3", "org/three", 10, 1],
      ]),
    );
    table.byKey.set(
      "t.cycle",
      rollup(
        "t.cycle",
        [
          ["r1", "org/one", 12, 3],
          ["r2", "org/two", 24, 2],
          ["r3", "org/three", 44, 1],
        ],
        { computation: "median" },
      ),
    );
    mocks.collections = { rollup: table };
    render(<DomainLensView config={TABLE_CONFIG} />);

    expect(screen.getByText("Repositories ranked · 3 repositories")).toBeInTheDocument();
    const rows = screen.getAllByRole("row").slice(1);
    expect(rows[0]).toHaveTextContent("org/two");
    expect(rows[0]).toHaveTextContent("60");
    expect(rows[0]).toHaveTextContent("24");
    expect(rows[0]).toHaveTextContent("2");
    expect(rows[1]).toHaveTextContent("org/one");
    expect(rows[2]).toHaveTextContent("Other (1)");
    expect(rows[2]).toHaveTextContent("10");
    expect(rows[2]).toHaveTextContent("—");
  });

  it("keeps two repositories that share a label as two rows", () => {
    const table = emptyCollection();
    table.byKey.set(
      "t.commits",
      rollup("t.commits", [
        ["src-a:org/app", "org/app", 40, 2],
        ["src-b:org/app", "org/app", 10, 1],
      ]),
    );
    mocks.collections = { rollup: table };
    render(<DomainLensView config={TABLE_CONFIG} />);

    const rows = screen.getAllByRole("row").slice(1);
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent("40");
    expect(rows[1]).toHaveTextContent("10");
  });

  it("renders nothing for a single row (empty-shell rule)", () => {
    const table = emptyCollection();
    table.byKey.set("t.commits", rollup("t.commits", [["r1", "org/one", 40, 3]]));
    mocks.collections = { rollup: table };
    render(<DomainLensView config={TABLE_CONFIG} />);
    expect(screen.queryByText(/Repositories ranked/)).not.toBeInTheDocument();
  });

  it("opens the tail from the remainder row, and folds it back", async () => {
    const user = userEvent.setup();
    const table = emptyCollection();
    table.byKey.set(
      "t.commits",
      rollup("t.commits", [
        ["r1", "org/one", 40, 3],
        ["r2", "org/two", 60, 2],
        ["r3", "org/three", 10, 1],
      ])
    );
    mocks.collections = { rollup: table };
    render(<DomainLensView config={TABLE_CONFIG} />);

    expect(screen.queryByText("org/three")).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Other (1)" }));
    expect(screen.getByText("org/three")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Show top 2" }));
    expect(screen.queryByText("org/three")).not.toBeInTheDocument();
  });

  it("shows a retryable error card when the rollup request fails", () => {
    const table = emptyCollection();
    table.isError = true;
    mocks.collections = { rollup: table };
    render(<DomainLensView config={TABLE_CONFIG} />);
    expect(screen.getByText(/unable to load/i)).toBeInTheDocument();
  });
});

describe("ownership (concentration risk per dimension value)", () => {
  const OWNERSHIP_CONFIG: LensConfig = {
    title: "T",
    sections: [
      { kind: "headline", metrics: ["t.commits"] },
      {
        kind: "ownership",
        metric: "t.commits",
        dimension: "repository",
        title: "Ownership concentration",
      },
    ],
  };

  function breakdownRow(id: string, repo: string, value: number) {
    return {
      entity_id: id,
      dimensions: [{ key: "repository", value: repo, label: repo }],
      value,
    };
  }

  it("computes top-1/top-3 shares per value without naming anyone", () => {
    const comp = emptyCollection();
    comp.byKey.set("t.commits", {
      ...metric("t.commits", []),
      breakdown: {
        view: "breakdown",
        values: [
          breakdownRow(pid("a"), "alpha", 70),
          breakdownRow(pid("b"), "alpha", 20),
          breakdownRow(pid("c"), "alpha", 10),
          breakdownRow(pid("a"), "beta", 30),
          breakdownRow(pid("b"), "beta", 30),
          breakdownRow(pid("c"), "beta", 40),
          breakdownRow(pid("d"), "beta", 20),
        ],
      },
    } as never);
    mocks.collections = { breakdown: comp };
    render(<DomainLensView config={OWNERSHIP_CONFIG} />);

    expect(screen.getByText("Ownership concentration")).toBeInTheDocument();
    expect(
      screen.getByRole("img", { name: /alpha: top person 70%, top three 100%/ }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("img", { name: /beta: top person 33%, top three 83%/ }),
    ).toBeInTheDocument();
    expect(screen.queryByText("a")).not.toBeInTheDocument();
  });

  it("keeps the names out of the row and puts them on the segment", async () => {
    const user = userEvent.setup();
    const comp = emptyCollection();
    comp.byKey.set("t.commits", {
      ...metric("t.commits", []),
      breakdown: {
        view: "breakdown",
        values: [
          breakdownRow(pid("a"), "alpha", 70),
          breakdownRow(pid("b"), "alpha", 20),
          breakdownRow(pid("c"), "alpha", 10),
          breakdownRow(pid("a"), "beta", 30),
          breakdownRow(pid("b"), "beta", 40),
        ],
      },
    } as never);
    mocks.collections = { breakdown: comp };
    render(<DomainLensView config={OWNERSHIP_CONFIG} />);

    expect(screen.queryByText(/Top person ·/)).not.toBeInTheDocument();

    const bar = screen.getByRole("img", { name: /alpha: top person 70%/ });
    await user.hover(bar.firstElementChild as Element);
    expect(await screen.findByText(/Top person · 70% · a/)).toBeInTheDocument();
  });

  it("reaches the rows beyond the first few, and folds them back", async () => {
    const user = userEvent.setup();
    const comp = emptyCollection();
    const repos = Array.from({ length: 13 }, (_, i) => `repo-${i}`);
    comp.byKey.set("t.commits", {
      ...metric("t.commits", []),
      breakdown: {
        view: "breakdown",
        values: repos.flatMap((repo, i) => [
          breakdownRow(pid("a"), repo, 100 - i),
          breakdownRow(pid("b"), repo, 10),
        ]),
      },
    } as never);
    mocks.collections = { breakdown: comp };
    render(<DomainLensView config={OWNERSHIP_CONFIG} />);

    const hidden = repos[repos.length - 1]!;
    expect(screen.queryByText(hidden)).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /^\+\d+ more$/ }));
    expect(screen.getByText(hidden)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /^Show top \d+$/ }));
    expect(screen.queryByText(hidden)).not.toBeInTheDocument();
  });

  it("renders nothing with fewer than two values", () => {
    const comp = emptyCollection();
    comp.byKey.set("t.commits", {
      ...metric("t.commits", []),
      breakdown: {
        view: "breakdown",
        values: [breakdownRow(pid("a"), "alpha", 70)],
      },
    } as never);
    mocks.collections = { breakdown: comp };
    render(<DomainLensView config={OWNERSHIP_CONFIG} />);
    expect(screen.queryByText("Ownership concentration")).not.toBeInTheDocument();
  });
});

describe("descending into one dimension value", () => {
  const SCOPED_CONFIG: LensConfig = {
    title: "Dev · Repositories",
    tagline: "activity, reach & risk",
    sections: [
      { kind: "headline", metrics: ["t.commits"] },
      {
        kind: "dimension-table",
        title: "Repositories ranked",
        dimension: "repository",
        noun: "repositories",
        limit: 2,
        metrics: ["t.commits"],
      },
    ],
    drilldown: {
      dimension: "repository",
      tagline: "one repository",
      sections: [
        { kind: "headline", metrics: ["t.commits"] },
        {
          kind: "contributors",
          metric: "t.commits",
          title: "Top contributors",
        },
        {
          kind: "heatmap-hours",
          metric: "t.commits",
          title: "When commits land",
          caption: "Weekday × two-hour block, in UTC.",
        },
      ],
    },
  };

  function rollupOf(values: Array<[string, string, number, number]>) {
    const table = emptyCollection();
    table.byKey.set("t.commits", {
      ...metric("t.commits", []),
      rollup: {
        view: "rollup",
        dimensions: ["repository"],
        values: values.map(([value, label, v, persons]) => ({
          dimensions: [{ key: "repository", value, label }],
          value: v,
          contributing_entity_count: persons,
        })),
      },
    } as never);
    return table;
  }

  it("opens the value from a table row and comes back through the breadcrumb", async () => {
    const user = userEvent.setup();
    mocks.collections = {
      rollup: rollupOf([
        ["src:acme/api", "acme/api", 60, 3],
        ["src:acme/web", "acme/web", 40, 2],
      ]),
    };
    render(<DomainLensView config={SCOPED_CONFIG} />);

    await user.click(screen.getByRole("button", { name: "acme/api" }));
    expect(portalRouter.pathname).toBe("/explore/dev/repositories/src:acme/api");

    expect(
      screen.getByRole("heading", { level: 1, name: /acme\/api/ }),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("Repositories ranked · 2 repositories"),
    ).not.toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: "Dev · Repositories" }),
    );
    expect(portalRouter.pathname).toBe("/explore/dev/repositories");
  });

  it("filters every request it makes to the value under inspection", () => {
    act(() => portalRouter.go(`/explore/dev/repositories/${encodePathValue("src:acme/api")}`));
    render(<DomainLensView config={SCOPED_CONFIG} />);

    const asked = mocks.requested.flatMap((c) => c.metrics);
    expect(asked.length).toBeGreaterThan(0);
    for (const metric of asked) {
      expect(metric.filters, metric.key).toEqual([
        { dimension: "repository", values: ["src:acme/api"] },
      ]);
    }
  });

  it("opens an hour block from its column, and leaves the cells inert", async () => {
    const user = userEvent.setup();
    const openEvidenceTargets = vi.fn();
    const hours = emptyCollection();
    hours.byKey.set("t.commits", {
      ...metric("t.commits", []),
      timeseries: {
        view: "timeseries",
        bucket: "day",
        dimensions: ["hour_block"],
        series: IDS.map((id) => ({
          entity_id: id,
          dimensions: [{ key: "hour_block", value: "08", label: "08–10" }],
          points: [{ bucket_start: "2026-10-05", value: 3 }],
        })),
      },
    } as never);
    mocks.collections = { hours };
    mocks.grid.byKey = new Map([
      [
        "t.commits",
        metric("t.commits", IDS.map((id) => [id, 10] as [string, number]), {
          label: "Commits",
          drilldown: { granularity: ["event"] },
          selection: {
            metric_key: "t.commits",
            entity: { type: "person", ids: IDS },
            period: { from: "2026-07-20", to: "2026-07-26" },
            filters: [],
          },
        } as Partial<NormalizedMetricResult>),
      ],
    ]);
    act(() => portalRouter.go(`/explore/dev/repositories/${encodePathValue("src:acme/api")}`));

    render(
      <EvidenceDialogContext.Provider
        value={{
          openEvidence: vi.fn(),
          openEvidenceTargets,
          openEvidencePeople: vi.fn(),
        }}
      >
        <DomainLensView config={SCOPED_CONFIG} />
      </EvidenceDialogContext.Provider>,
    );

    expect(
      screen.getAllByRole("button", { name: /Open the records from the/ }),
    ).toHaveLength(12);

    await user.click(
      screen.getByRole("button", {
        name: "Open the records from the 08:00 block",
      }),
    );

    const [targets] = openEvidenceTargets.mock.calls[0]!;
    expect(targets[0].selection.filters).toEqual([
      { dimension: "repository", values: ["src:acme/api"] },
      { dimension: "hour_block", values: ["08"] },
    ]);
    expect(screen.getByTitle(/^Mon 08:00/).tagName).toBe("DIV");
  });

  it("ignores a value the lens has no screen for", () => {
    act(() => portalRouter.go(`/explore/dev/repositories/${encodePathValue("src:acme/api")}`));
    render(
      <DomainLensView
        config={{
          title: "Dev · Test",
          sections: [{ kind: "headline", metrics: ["t.commits"] }],
        }}
      />,
    );

    expect(
      screen.getByRole("heading", { level: 1, name: "Dev · Test" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("navigation")).not.toBeInTheDocument();
    for (const metric of mocks.requested.flatMap((c) => c.metrics)) {
      expect(metric.filters, metric.key).toBeUndefined();
    }
  });

  it("draws the heatmap from the hour blocks the metric reported", () => {
    const hours = emptyCollection();
    hours.byKey.set("t.commits", {
      ...metric("t.commits", []),
      timeseries: {
        view: "timeseries",
        bucket: "day",
        dimensions: ["hour_block"],
        series: IDS.map((id) => ({
          entity_id: id,
          dimensions: [{ key: "hour_block", value: "08", label: "08–10" }],
          points: [{ bucket_start: "2026-10-05", value: 3 }],
        })),
      },
    } as never);
    mocks.collections = { hours };
    act(() => portalRouter.go(`/explore/dev/repositories/${encodePathValue("src:acme/api")}`));
    render(<DomainLensView config={SCOPED_CONFIG} />);

    expect(screen.getByText(/When commits land · 12/)).toBeInTheDocument();
    expect(screen.getByTitle(/^Mon 08:00 · 12/)).toBeInTheDocument();
    expect(screen.getByTitle(/^Tue 08:00 · 0/)).toBeInTheDocument();
  });
});
