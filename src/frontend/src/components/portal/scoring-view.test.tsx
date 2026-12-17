// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});

import { portalRouter } from "@/test/portal-router";

import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScoreDetail, ScoreList } from "@/api/scoring-client";
import { CustomApiError } from "@/api/custom-client";
import i18n from "@/i18n";

interface ListQuery {
  data: ScoreList | null;
  isPending: boolean;
  isError: boolean;
  error: unknown;
}

const mocks = vi.hoisted(() => ({
  list: { data: null as ScoreList | null, isPending: false, isError: false, error: null as unknown },
  roster: null as ListQuery | null,
  filtered: null as ListQuery | null,
  detail: { data: undefined as ScoreDetail | undefined, isPending: false, isError: false, error: null as unknown },
  definitions: {} as Record<
    string,
    { metric_key?: string; label?: string; description: string | null; explanation: string | null; drilldown?: { granularity: string[] } }
  >,
  personal: [] as Array<{ metric_key: string; label?: string; description: string | null; explanation: string | null }>,
}));

vi.mock("@/queries/scoring", () => ({
  useScoreList: (role?: string) => (role ? (mocks.filtered ?? mocks.list) : (mocks.roster ?? mocks.list)),
  useScoreDetail: () => mocks.detail,
}));

vi.mock("@/queries/metric-definitions", () => ({
  useMetricDefinition: (key: string | null) => (key ? (mocks.definitions[key] ?? null) : null),
}));

vi.mock("@/queries/metrics-view", () => ({
  usePersonalMetricDefinitions: () => ({ data: mocks.personal }),
}));

vi.mock("@/components/portal/personal-records-dialog", () => ({
  PersonalRecordsDialog: ({
    target,
    range,
  }: {
    target: { metric: { label: string }; personId: string; personName: string; value: string } | null;
    range: { from: string; to: string };
  }) =>
    target ? (
      <div role="dialog" aria-label={target.metric.label}>
        {`${target.personId} ${target.personName} ${target.value} ${range.from}..${range.to}`}
      </div>
    ) : null,
}));

import { EvidenceDialogContext } from "@/components/metric-evidence-context";

import { roleChoices } from "@/lib/portal/score-role-choices";

import { ScoreListView, ScoringScreen } from "./scoring-view";

const MANAGER = "00000000-0000-4000-8000-000000000001";
const REPORT = "00000000-0000-4000-8000-000000000002";

function list(): ScoreList {
  return {
    run_id: "run-1",
    from: "2026-09-11",
    to: "2026-12-10",
    compare_from: "2026-06-13",
    compare_to: "2026-09-11",
    formula_version: "1.2",
    show_ranks: true,
    has_reports: true,
    scored: 2,
    median: 50,
    roles: [{ id: "00000000-0000-4000-8000-0000000000a1", name: "IC" }],
    role: null,
    pillars: [],
    people: [
      row(MANAGER, "Ada Manager", 70, 1, 4),
      row(REPORT, "Bea Report", 40, 2, -3),
    ],
  };
}

function row(id: string, name: string, score: number, rank: number, delta: number): ScoreList["people"][number] {
  return {
    person_id: id,
    name,
    scored: true,
    score,
    band: score >= 50 ? "Solid" : "Developing",
    rank,
    delta,
    main_role: { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" },
    is_additional: false,
    pillars: [],
  };
}

function twoPillars(): ScoreDetail {
  const base = detail();
  const flow = base.person.pillars[0]!;

  return {
    ...base,
    person: {
      ...base.person,
      pillars: [
        { ...flow, weight: 60 },
        {
          ...flow,
          id: "care",
          name: "Care",
          weight: 40,
          metrics: [
            { ...flow.metrics[0]!, metric_id: "reviews", label: "Reviews performed", unit: "reviews", weight: 3 },
            { ...flow.metrics[0]!, metric_id: "comments", label: "Comments on others", unit: "comments", weight: 1 },
          ],
        },
      ],
    },
  };
}

function detail(): ScoreDetail {
  return {
    run_id: "run-1",
    from: "2026-09-11",
    to: "2026-12-10",
    compare_from: "2026-06-13",
    compare_to: "2026-09-11",
    formula_version: "1.2",
    show_ranks: true,
    has_reports: true,
    winsor_low: 5,
    winsor_high: 95,
    scored: 2,
    median: 50,
    bands: [
      { name: "Building", from: 0, to: 29 },
      { name: "Developing", from: 30, to: 49 },
      { name: "Solid", from: 50, to: 69 },
      { name: "Strong", from: 70, to: 100 },
    ],
    roles: [],
    role: null,
    main_role: { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" },
    additional_roles: [],
    is_additional: false,
    person: {
      person_id: REPORT,
      name: "Bea Report",
      scored: true,
      score: 40,
      band: "Developing",
      rank: 2,
      main_role: { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" },
      is_additional: false,
      pillars: [
        {
          id: "flow",
          name: "Flow",
          weight: 100,
          points: 40,
          level: 40,
          band: "Developing",
          metrics: [
            {
              metric_id: "friction",
              label: "Review wait",
              unit: "share",
              raw: 0.43,
              percentile: 40,
              median: 0.2,
              weight: 100,
              better: "less",
              source: { kind: "builtin", metric_key: "git.review_wait_share" },
            },
          ],
        },
      ],
      change: {
        was: 42,
        now: 40,
        total: -2,
        from_this_person: -6,
        from_peers: 4,
        pillars: [{ id: "flow", was: 42, now: 40, delta: -2 }],
      },
    },
  };
}

function notScored(): ScoreDetail {
  const base = detail();

  return {
    ...base,
    formula_version: null,
    bands: [],
    median: null,
    person: { ...base.person, scored: false, score: null, band: null, rank: null, pillars: [], change: null },
  };
}

const IC_ROLE = "00000000-0000-4000-8000-0000000000a1";
const MANAGER_ROLE = "00000000-0000-4000-8000-0000000000a2";
const PM_ROLE = "00000000-0000-4000-8000-0000000000a3";
const REVIEWER_ROLE = "00000000-0000-4000-8000-0000000000a4";

const IC = { id: IC_ROLE, name: "IC" };
const MANAGER_CHIP = { id: MANAGER_ROLE, name: "Manager" };
const PM = { id: PM_ROLE, name: "PM" };
const REVIEWER = { id: REVIEWER_ROLE, name: "Reviewer" };

function visibleSet(
  roles: ScoreList["roles"],
  assignments: Array<[string, string, ScoreList["roles"][number]]>,
): ScoreList {
  const data = list();
  data.role = null;
  data.roles = roles;
  data.people = assignments.map(([id, name, role], index) => ({
    ...row(id, name, 70 - index, index + 1, 0),
    main_role: role,
  }));

  return data;
}

function loaded<T>(data: T) {
  return { data, isPending: false, isError: false, error: null };
}

function chipLabels(): string[] {
  return screen.getAllByRole("tab").map((tab) => tab.textContent ?? "");
}

describe("ScoreListView role chips", () => {
  beforeEach(async () => {
    await i18n.changeLanguage("en");
  });

  it("hides the chip row when the visible set has one role", () => {
    const data = visibleSet(
      [IC, MANAGER_CHIP],
      [
        [MANAGER, "Ada Example", IC],
        [REPORT, "Bea Example", IC],
      ],
    );
    render(<ScoreListView list={data} roleChoices={roleChoices(data, data)} onOpen={() => undefined} />);

    expect(screen.queryByRole("tablist")).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "All" })).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "Manager" })).not.toBeInTheDocument();
    expect(screen.getByRole("table")).toBeInTheDocument();
    expect(screen.getByText("Ada Example")).toBeInTheDocument();
  });

  it.each([
    {
      name: "two roles",
      catalog: [IC, MANAGER_CHIP],
      held: [IC, MANAGER_CHIP],
      chips: ["All", "IC", "Manager"],
    },
    {
      name: "a catalog role that nobody holds",
      catalog: [IC, MANAGER_CHIP, PM],
      held: [IC, PM],
      chips: ["All", "IC", "PM"],
    },
    {
      name: "three roles",
      catalog: [IC, MANAGER_CHIP, PM, REVIEWER],
      held: [IC, MANAGER_CHIP, PM],
      chips: ["All", "IC", "Manager", "PM"],
    },
  ])("shows All and each held role when the visible set has $name", ({ catalog, held, chips }) => {
    const data = visibleSet(
      catalog,
      held.map((role, index) => [`person-${index}`, `Person ${index}`, role]),
    );
    render(<ScoreListView list={data} roleChoices={roleChoices(data, data)} onOpen={() => undefined} />);

    expect(chipLabels()).toEqual(chips);
    expect(screen.getByRole("tab", { name: "All" })).toHaveAttribute("aria-selected", "true");
  });
});

describe("ScoringScreen", () => {
  beforeEach(async () => {
    portalRouter.reset("/people/manager/team/score");
    mocks.list = { data: list(), isPending: false, isError: false, error: null };
    mocks.roster = null;
    mocks.filtered = null;
    mocks.detail = { data: undefined, isPending: false, isError: false, error: null };
    mocks.definitions = {
      "git.review_wait_share": {
        description: "Typical share of pull request cycle time spent waiting for first review",
        explanation: "Median percentage of open-to-merge time elapsed before the first submitted review.",
      },
    };
    mocks.personal = [];
    await i18n.changeLanguage("en");
  });

  it("explains what a metric is and how it is calculated in the score pillars and the calculation", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    await user.click(screen.getByRole("button", { name: "How it was calculated" }));

    const about = screen.getAllByRole("button", { name: "About Review wait" });
    expect(about).toHaveLength(2);
    await user.click(about[1]);
    expect(
      await screen.findByText("Typical share of pull request cycle time spent waiting for first review"),
    ).toBeInTheDocument();
    expect(screen.getByText("How it is calculated")).toBeInTheDocument();
    expect(
      screen.getByText("Median percentage of open-to-merge time elapsed before the first submitted review."),
    ).toBeInTheDocument();
  });

  function personalDetail(): ScoreDetail {
    const personal = detail();
    personal.person.pillars[0].metrics[0] = {
      ...personal.person.pillars[0].metrics[0],
      label: "Tasks shipped",
      unit: "tasks",
      raw: 7,
      source: { kind: "personal", metric_id: "7b0c3d1e-0000-4000-8000-000000000009" },
    };

    return personal;
  }

  function withEvidence(openEvidenceTargets = vi.fn()) {
    render(
      <EvidenceDialogContext.Provider
        value={{ openEvidence: vi.fn(), openEvidenceTargets, openEvidencePeople: vi.fn() }}
      >
        <ScoringScreen person={MANAGER} />
      </EvidenceDialogContext.Provider>,
    );

    return openEvidenceTargets;
  }

  it("opens the evidence dialog of a built-in metric for the person and the score window", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.definitions["git.review_wait_share"] = {
      ...mocks.definitions["git.review_wait_share"]!,
      metric_key: "git.review_wait_share",
      label: "Review wait share",
      drilldown: { granularity: ["event"] },
    };
    mocks.detail = loaded(detail());
    const openEvidenceTargets = withEvidence();

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    await user.click(screen.getByRole("button", { name: "Records behind Review wait" }));

    const selection = {
      metric_key: "git.review_wait_share",
      entity: { type: "person", id: REPORT },
      period: { from: "2026-09-11", to: "2026-12-09" },
      filters: [],
      display_dimensions: [],
    };
    expect(openEvidenceTargets).toHaveBeenCalledExactlyOnceWith(
      [{ selection, label: "Review wait share" }],
      {
        activeMetricKey: "git.review_wait_share",
        title: expect.stringMatching(/^Review wait share · Bea Report · 0\.43 share · 11 Sept? – 9 Dec$/),
      },
    );
  });

  it("opens the personal records dialog of a personal metric for the person and the score window", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.personal = [
      {
        metric_key: "personal.7b0c3d1e-0000-4000-8000-000000000009",
        label: "Tasks shipped",
        description: "Tasks I shipped",
        explanation: null,
      },
    ];
    mocks.detail = loaded(personalDetail());
    const openEvidenceTargets = withEvidence();

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    await user.click(screen.getByRole("button", { name: "Records behind Tasks shipped" }));

    expect(screen.getByRole("dialog", { name: "Tasks shipped" })).toHaveTextContent(
      `${REPORT} Bea Report 7 tasks 2026-09-11..2026-12-09`,
    );
    expect(openEvidenceTargets).not.toHaveBeenCalled();
  });

  it("opens no records panel of its own from a metric value", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.definitions["git.review_wait_share"]!.drilldown = { granularity: ["event"] };
    mocks.detail = loaded(detail());
    withEvidence();

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    await user.click(screen.getByRole("button", { name: "Records behind Review wait" }));

    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.queryByText("Search records")).not.toBeInTheDocument();
  });

  it.each([
    ["a built-in metric without a drilldown", () => detail(), true],
    [
      "a built-in metric outside an evidence provider",
      () => {
        mocks.definitions["git.review_wait_share"]!.drilldown = { granularity: ["event"] };
        return detail();
      },
      false,
    ],
    ["a personal metric the caller cannot list", () => personalDetail(), true],
    [
      "a metric without a source",
      () => {
        const bare = detail();
        bare.person.pillars[0].metrics[0] = { ...bare.person.pillars[0].metrics[0], source: null };
        return bare;
      },
      true,
    ],
  ])("keeps the value of %s as plain text", async (_name, build, provided) => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = loaded(build());
    if (provided) withEvidence();
    else render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));

    expect(within(screen.getByTestId("scoring-metric-row")).getByText(/^(0\.43 share|7 tasks)$/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Records behind/ })).not.toBeInTheDocument();
  });

  it("explains a personal metric with its own description", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const personal = detail();
    personal.person.pillars[0].metrics[0] = {
      ...personal.person.pillars[0].metrics[0],
      source: { kind: "personal", metric_id: "7b0c3d1e-0000-4000-8000-000000000009" },
    };
    mocks.personal = [
      {
        metric_key: "personal.7b0c3d1e-0000-4000-8000-000000000009",
        description: "Reviews the person left on other people's pull requests.",
        explanation: null,
      },
    ];
    mocks.detail = loaded(personal);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    await user.click(screen.getByRole("button", { name: "About Review wait" }));

    expect(await screen.findByText("Reviews the person left on other people's pull requests.")).toBeInTheDocument();
    expect(screen.queryByText("How it is calculated")).not.toBeInTheDocument();
  });

  it("shows no metric info for a run saved without metric sources", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const old = detail();
    old.person.pillars[0].metrics[0] = { ...old.person.pillars[0].metrics[0], source: null };
    mocks.detail = loaded(old);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));

    expect(screen.queryByRole("button", { name: "About Review wait" })).not.toBeInTheDocument();
  });

  it("selects a role from the chip bar and can return to all roles", async () => {
    const user = userEvent.setup();
    const data = visibleSet(
      [IC, MANAGER_CHIP],
      [
        [MANAGER, "Ada Example", IC],
        [REPORT, "Bea Example", MANAGER_CHIP],
      ],
    );
    mocks.list = { data, isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("tab", { name: "IC" }));
    expect(portalRouter.search.role).toBe("00000000-0000-4000-8000-0000000000a1");

    await user.click(screen.getByRole("tab", { name: "All" }));
    expect(portalRouter.search.role).toBeUndefined();
  });

  it("shows the main role after the name and opens each additional role from a button", async () => {
    const user = userEvent.setup();
    const manager = "00000000-0000-4000-8000-0000000000a2";
    const reviewer = "00000000-0000-4000-8000-0000000000a3";
    portalRouter.set({ focus: REPORT });
    mocks.detail = {
      data: {
        ...detail(),
        additional_roles: [
          { id: manager, name: "Manager", score: 70, band: "Strong" },
          { id: reviewer, name: "Reviewer", score: 54, band: "Solid" },
        ],
      },
      isPending: false,
      isError: false,
      error: null,
    };
    render(<ScoringScreen person={MANAGER} />);

    const pillars = screen.getByRole("heading", { name: "Score pillars" });
    const extra = screen.getByRole("heading", { name: "Additional roles" });
    const how = screen.getByRole("button", { name: "How it was calculated" });
    expect(pillars.compareDocumentPosition(extra) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(extra.compareDocumentPosition(how) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Work profile · Bea Report · IC" })).toBeInTheDocument();
    expect(screen.queryByText("Main role · IC")).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: /Manager|Reviewer/ })).not.toBeInTheDocument();
    expect(screen.getByText("Manager · 70 · Strong")).toBeInTheDocument();
    expect(screen.getByText("Reviewer · 54 · Solid")).toBeInTheDocument();

    const managerButton = screen.getByRole("button", { name: "Open the Manager role profile" });
    managerButton.focus();
    await user.keyboard("{Enter}");
    expect(portalRouter.search.role).toBe(manager);

    await user.click(screen.getByRole("button", { name: "Open the Reviewer role profile" }));
    expect(portalRouter.search.role).toBe(reviewer);
  });

  it("marks an additional role page and lists the other roles with a score", async () => {
    const user = userEvent.setup();
    const manager = "00000000-0000-4000-8000-0000000000a2";
    const reviewer = "00000000-0000-4000-8000-0000000000a3";
    const ic = "00000000-0000-4000-8000-0000000000a1";
    portalRouter.set({ focus: REPORT, role: manager });
    mocks.detail = {
      data: {
        ...detail(),
        is_additional: true,
        role: { id: manager, name: "Manager" },
        main_role: { id: ic, name: "IC", score: 61, band: "Solid" },
        additional_roles: [
          { id: manager, name: "Manager", score: 70, band: "Strong" },
          { id: reviewer, name: "Reviewer", score: null, band: null },
        ],
      },
      isPending: false,
      isError: false,
      error: null,
    };
    render(<ScoringScreen person={MANAGER} />);

    const pillars = screen.getByRole("heading", { name: "Score pillars" });
    const others = screen.getByRole("heading", { name: "Other roles" });
    const how = screen.getByRole("button", { name: "How it was calculated" });
    expect(pillars.compareDocumentPosition(others) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(others.compareDocumentPosition(how) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Work profile · Bea Report · Manager" })).toBeInTheDocument();
    expect(screen.queryByText("Main role · IC")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Open the Manager role profile" })).not.toBeInTheDocument();
    expect(screen.getByText("IC · 61 · Solid · Main")).toBeInTheDocument();
    expect(screen.getByText("Reviewer · — · Not scored")).toBeInTheDocument();

    const back = screen.getByRole("button", { name: "Open the IC role profile" });
    back.focus();
    await user.keyboard("{Enter}");
    expect(portalRouter.search.role).toBeUndefined();
  });

  it("shows an n/a metric without a highlight and with the share tooltip", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const missing = detail();
    missing.person.pillars[0].metrics[0] = {
      ...missing.person.pillars[0].metrics[0],
      raw: null,
      median: null,
      percentile: null,
      applicable: false,
      share: null,
    };
    mocks.detail = loaded(missing);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    const value = within(screen.getByTestId("scoring-metric-row")).getByRole("button", { name: "n/a" });
    expect(value).not.toHaveClass("bg-amber-100");
    expect(value).toHaveAttribute("aria-describedby");
    expect(value).toHaveClass("underline");
    expect(document.getElementById(value.getAttribute("aria-describedby") ?? "")).toHaveTextContent(
      "Nothing to measure in this period. This metric gives no score. Its share goes to the other metrics of the pillar.",
    );
    expect(screen.getByTestId("scoring-metric-weight")).toHaveTextContent("—");
    expect(screen.getByText("Median —")).toBeInTheDocument();
  });

  it("shows a less-is-better count with no source data as n/a with no share", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const sourceless = detail();
    sourceless.person.pillars[0].metrics[0] = {
      ...sourceless.person.pillars[0].metrics[0],
      label: "Stale in progress",
      unit: "tasks",
      better: "less",
      no_value: "zero",
      raw: null,
      percentile: 0,
      applicable: false,
      share: null,
    };
    mocks.detail = loaded(sourceless);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    const row = screen.getByTestId("scoring-metric-row");
    expect(within(row).getByRole("button", { name: "n/a" })).toBeInTheDocument();
    expect(within(row).queryByText("0")).not.toBeInTheDocument();
    expect(screen.getByTestId("scoring-metric-weight")).toHaveTextContent("—");
  });

  it("keeps a stored run's missing value as 0 with its weight share", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const missing = detail();
    missing.person.pillars[0].metrics[0] = {
      ...missing.person.pillars[0].metrics[0],
      raw: null,
      median: null,
    };
    mocks.definitions["git.review_wait_share"] = {
      ...mocks.definitions["git.review_wait_share"]!,
      drilldown: { granularity: ["event"] },
    };
    mocks.detail = loaded(missing);
    withEvidence();

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    const value = within(screen.getByTestId("scoring-metric-row")).getByText("0");
    expect(value).toHaveClass("bg-amber-100");
    expect(screen.queryByRole("button", { name: /^Records behind/ })).not.toBeInTheDocument();
    expect(screen.getByTestId("scoring-metric-weight")).toHaveTextContent(/^100% of pillar$/);
  });

  it("opens the caller's own profile when the caller has no reports", () => {
    mocks.list = { data: { ...list(), has_reports: false }, isPending: false, isError: false, error: null };
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("heading", { name: "Work profile · Bea Report · IC" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /All profiles/ })).not.toBeInTheDocument();
  });

  it("lists the people identity returned and opens one score", async () => {
    const user = userEvent.setup();
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("Ada Manager")).toBeInTheDocument();
    expect(screen.getByText("Bea Report")).toBeInTheDocument();
    expect(screen.queryByText("Cyd Stranger")).not.toBeInTheDocument();

    await user.click(screen.getByText("Bea Report"));
    expect(portalRouter.search.focus).toBe(REPORT);
  });

  it("shows the person score, the split, and the unscored context", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getAllByText("40").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Developing").length).toBeGreaterThan(0);
    expect(screen.getByText("-6")).toBeInTheDocument();
    expect(screen.getByText("+4")).toBeInTheDocument();
    expect(screen.getByText("From the peers")).toBeInTheDocument();
    expect(screen.getByText("From this person")).toBeInTheDocument();
  });

  it("closes the pillar list with a total row instead of an equation", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByTestId("scoring-total")).toHaveTextContent(/^Total40 pts$/);
    expect(screen.queryByText(/40 = 40/)).not.toBeInTheDocument();
  });

  it("shows no rank and no person ahead on a person's score", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.queryByText(/Rank \d+ of/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Ada Manager/)).not.toBeInTheDocument();
    expect(screen.getByText("Median of the 2 is 50")).toBeInTheDocument();
  });

  it("keeps the Rank column in the list of scores", () => {
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("columnheader", { name: "Rank" })).toBeInTheDocument();
  });

  it("does not call a scored person unscored when the run has no comparison", () => {
    portalRouter.set({ focus: REPORT });
    const scored = detail();
    scored.person.change = null;
    mocks.detail = loaded(scored);
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("heading", { name: "Work profile · Bea Report · IC" })).toBeInTheDocument();
    expect(screen.queryByText(/Not enough activity/)).not.toBeInTheDocument();
  });

  it("labels the period like the period bar", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 6, 10));
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText(/Formula 1\.2 · 11 Sept? – 9 Dec/)).toBeInTheDocument();
    expect(screen.queryByText(/org-relative/)).not.toBeInTheDocument();
    vi.useRealTimers();
  });

  it("names the exact scored window on a person's score", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 6, 10));
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText(/11 Sept? – 9 Dec/)).toBeInTheDocument();
    expect(screen.queryByText(/org-relative/)).not.toBeInTheDocument();
    expect(screen.queryByText(/this window/)).not.toBeInTheDocument();
    vi.useRealTimers();
  });

  it("labels the comparison window like the period bar", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 6, 10));
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText(/13 Jun – 10 Sept?/)).toBeInTheDocument();
    expect(screen.queryByText("6 May – 5 Jun")).not.toBeInTheDocument();
    vi.useRealTimers();
  });

  it("shows no Experimental badge on a person's score", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.queryByText("Experimental")).not.toBeInTheDocument();
  });

  it("explains the team part of the change", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: "About From the peers" }));

    expect(await screen.findByText(/because the other people's numbers changed/)).toBeInTheDocument();
  });

  it("explains the person's own part of the change", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: "About From this person" }));

    expect(await screen.findByText(/because Bea Report's own numbers changed/)).toBeInTheDocument();
  });

  it("adds no line under the first-ranked person's score", () => {
    portalRouter.set({ focus: REPORT });
    const first = detail();
    first.person.rank = 1;
    mocks.detail = loaded(first);
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.queryByText(/First of/)).not.toBeInTheDocument();
  });

  it("titles the list Work profiles, without the formula version", () => {
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("heading", { name: "Work profiles" })).toBeInTheDocument();
  });

  it("titles a person's page with the person's name", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("heading", { name: "Work profile · Bea Report · IC" })).toBeInTheDocument();
    expect(screen.queryByText("Bea Report")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "← All profiles" })).toBeInTheDocument();
  });

  it("shows the formula version on a person's score", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("Formula 1.2")).toBeInTheDocument();
    expect(screen.queryByText("Scoring 1.2")).not.toBeInTheDocument();
  });

  it("keeps the calculation closed at the end of the page until it is opened", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    const toggle = screen.getByRole("button", { name: "How it was calculated" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("heading", { name: "How it works" })).not.toBeInTheDocument();
  });

  it("explains a metric, a pillar and the points in three short steps", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: "How it was calculated" }));

    expect(screen.getByRole("button", { name: "How it was calculated" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("heading", { name: "How it works" })).toBeInTheDocument();
    const steps = within(screen.getByTestId("scoring-steps")).getAllByRole("listitem");
    expect(steps).toHaveLength(3);
    expect(steps[0]).toHaveTextContent(
      "Each metric, for example PRs merged, becomes a percentile: 92 = ahead of 92% of the people.",
    );
    expect(steps[1]).toHaveTextContent(
      "A pillar groups the metrics about one part of the work, for example Delivery. It gets a value from 0 to 100: the weighted average of its metric percentiles.",
    );
    expect(steps[2]).toHaveTextContent("Pillar points = pillar value × pillar weight. The score is the sum of the points.");
    expect(screen.getByText(/Values below P5 count as P5/)).toBeInTheDocument();
    expect(
      screen.getByText(
        "A count with no data is 0. Where more is better, 0 gives no points. Where less is better and the source of the metric has no data for the person, the count is n/a.",
      ),
    ).toBeInTheDocument();
    expect(
      screen.getByText("n/a gives no score. Its share goes to the other metrics of the pillar."),
    ).toBeInTheDocument();
    expect(screen.queryByText("No value stays, counts as 0, and lowers the score.")).not.toBeInTheDocument();
    expect(screen.queryByText(/Score: 40 = 40/)).not.toBeInTheDocument();
  });

  it("shows no 'factor' or 'level' anywhere on a person's score", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    await user.click(screen.getByRole("button", { name: "How it was calculated" }));

    expect(document.body.textContent).not.toMatch(/factor|level/i);
  });

  it("names the change column in words in the list and on a person's score", () => {
    const { unmount } = render(<ScoringScreen person={MANAGER} />);
    expect(screen.getByRole("button", { name: "Change" })).toBeInTheDocument();
    expect(screen.queryByText("Δ")).not.toBeInTheDocument();
    unmount();

    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);
    expect(screen.getByRole("columnheader", { name: "Change" })).toBeInTheDocument();
    expect(screen.queryByText("Δ")).not.toBeInTheDocument();
  });

  it("names the section Score pillars and keeps a gap under the title", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("heading", { name: "Score pillars" })).toBeInTheDocument();
    expect(screen.queryByText("Score ingredients")).not.toBeInTheDocument();
    expect(screen.getByText(/^What the score is made of\./)).toHaveClass("mt-1.5");
  });

  it("keeps an open pillar open when another pillar opens", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: twoPillars(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    await user.click(screen.getByRole("button", { name: /Care/ }));

    expect(screen.getByRole("button", { name: /Flow/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: /Care/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("list", { name: "Flow metrics" })).toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Care metrics" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /Flow/ }));

    expect(screen.queryByRole("list", { name: "Flow metrics" })).not.toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Care metrics" })).toBeInTheDocument();
  });

  it("shows the weight of each metric in an open pillar", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const opened = twoPillars();
    opened.person.pillars[1]!.metrics[0] = { ...opened.person.pillars[1]!.metrics[0]!, weight: 75, share: 80 };
    opened.person.pillars[1]!.metrics[1] = { ...opened.person.pillars[1]!.metrics[1]!, weight: 25, share: 20 };
    mocks.detail = { data: opened, isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Care/ }));

    const rows = within(screen.getByRole("list", { name: "Care metrics" })).getAllByTestId("scoring-metric-row");
    expect(within(rows[0]!).getByTestId("scoring-metric-weight")).toHaveTextContent("80% of pillar (was 75%)");
    expect(within(rows[1]!).getByTestId("scoring-metric-weight")).toHaveTextContent("20% of pillar (was 25%)");
    expect(screen.queryByTestId("scoring-metric-weight-header")).not.toBeInTheDocument();
  });

  it("counts the metrics of each pillar in the score pillars", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("button", { name: /Flow/ })).toHaveTextContent(
      "100% · 1 of 1 metrics give a score",
    );
  });

  it("centres each band name under its range on the bar", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    const bands = within(screen.getByTestId("scoring-bands"));
    expect(bands.getByText("Building")).toHaveStyle({ width: "30%" });
    expect(bands.getByText("Strong")).toHaveStyle({ width: "30%" });
    for (const label of ["Building", "Developing", "Solid", "Strong"]) {
      expect(bands.getByText(label)).toHaveClass("text-center");
    }
  });

  it("draws each pillar as metric boxes, its value of 100, and its points", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const percent = detail();
    percent.person.pillars[0].metrics[0] = { ...percent.person.pillars[0].metrics[0], unit: "%", raw: 25.08 };
    mocks.detail = loaded(percent);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: "How it was calculated" }));

    const pillar = within(screen.getByTestId("scoring-scheme-pillar"));
    expect(pillar.getByText("Flow · 100% of the score")).toBeInTheDocument();
    expect(pillar.getByText("Review wait: 25%")).toBeInTheDocument();
    expect(pillar.getByText("Less is better")).toBeInTheDocument();
    expect(pillar.getByText("ahead of 40%")).toBeInTheDocument();
    expect(pillar.queryByText(/ · ahead of/)).not.toBeInTheDocument();
    expect(pillar.getByText("Flow: 40 of 100")).toBeInTheDocument();
    expect(pillar.queryByText(/40 × 100% ≈ 40$/)).not.toBeInTheDocument();
    expect(pillar.getByText("40 × 100% ≈ 40 pts")).toBeInTheDocument();
    expect(pillar.queryByText(/has one factor/)).not.toBeInTheDocument();
  });

  it("ends the scheme with the score and its band range", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: "How it was calculated" }));

    const result = within(screen.getByTestId("scoring-scheme-result"));
    expect(result.getByText("Score 40 of 100")).toBeInTheDocument();
    expect(result.getByText("Band: Developing, 30–49")).toBeInTheDocument();
  });

  it("shows no config version in the calculation", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: "How it was calculated" }));

    expect(screen.getByText("Flow: 40 of 100")).toBeInTheDocument();
    expect(screen.queryByText(/config v/)).not.toBeInTheDocument();
    expect(screen.queryByText(/built-in default/)).not.toBeInTheDocument();
  });

  it("shows each metric's share of its pillar and how they make the pillar value", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const partial = detail();
    partial.person.pillars[0].level = 48;
    partial.person.pillars[0].metrics = [
      { ...partial.person.pillars[0].metrics[0], weight: 10, share: 60 },
      {
        metric_id: "pickup",
        label: "Pickup time",
        unit: "d",
        raw: 2,
        percentile: 60,
        median: 3,
        weight: 90,
        share: 40,
        better: "less",
      },
    ];
    mocks.detail = loaded(partial);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: "How it was calculated" }));

    const pillar = within(screen.getByTestId("scoring-scheme-pillar"));
    const lines = pillar.getAllByTestId("scoring-scheme-metric-line").map((line) => line.textContent);
    expect(lines).toEqual([
      "Less is better",
      "ahead of 40%",
      "60% of Flow",
      "Less is better",
      "ahead of 60%",
      "40% of Flow",
    ]);
    expect(pillar.getByText("40 × 60% + 60 × 40% ≈ 48")).toBeInTheDocument();
    expect(pillar.queryByText(/mixes the factor percentiles/)).not.toBeInTheDocument();
  });

  it("hides the calculation section for a person who is not scored", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: notScored(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.queryByRole("button", { name: "How it was calculated" })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "How it works" })).not.toBeInTheDocument();
  });

  it("hides the formula line and the band bar of a not-scored person and keeps the window", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: notScored(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.queryByText(/Formula/)).not.toBeInTheDocument();
    expect(screen.queryByTestId("scoring-bands")).not.toBeInTheDocument();
    expect(screen.getByText(/11 Sept? – 9 Dec/)).toBeInTheDocument();
    expect(screen.getByText("Not scored")).toBeInTheDocument();
  });

  it("says there is no previous score when a scored person has no change", () => {
    portalRouter.set({ focus: REPORT });
    const first = detail();
    first.person.change = null;
    mocks.detail = loaded(first);
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("heading", { name: /What's changed/ })).toBeInTheDocument();
    expect(screen.getByText("No previous score")).toBeInTheDocument();
  });

  it("says nobody is scored and keeps the period when the visible set is empty", () => {
    const empty = list();
    empty.people = [];
    empty.scored = 0;
    empty.median = null;
    empty.formula_version = null;
    empty.roles = [IC, MANAGER_CHIP];
    mocks.list = loaded(empty);
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("Nobody is scored in this role.")).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
    expect(screen.queryByRole("tablist")).not.toBeInTheDocument();
    expect(screen.queryByText(/Formula/)).not.toBeInTheDocument();
    expect(screen.getByText(/11 Sept? – 9 Dec/)).toBeInTheDocument();
  });

  it("builds the chips from the whole visible set when a role filter narrows the table", () => {
    const full = visibleSet(
      [IC, MANAGER_CHIP, PM],
      [
        [MANAGER, "Ada Example", IC],
        [REPORT, "Bea Example", MANAGER_CHIP],
        ["00000000-0000-4000-8000-000000000003", "Cio Example", PM],
      ],
    );
    const narrowed: ScoreList = { ...full, role: IC, people: [full.people[0]!] };
    mocks.roster = loaded(full);
    mocks.filtered = loaded(narrowed);
    portalRouter.set({ role: IC_ROLE });
    render(<ScoringScreen person={MANAGER} />);

    expect(chipLabels()).toEqual(["All", "IC", "Manager", "PM"]);
    expect(screen.getByRole("tab", { name: "IC" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByText("Ada Example")).toBeInTheDocument();
    expect(screen.queryByText("Bea Example")).not.toBeInTheDocument();
    expect(screen.queryByText("Cio Example")).not.toBeInTheDocument();
  });

  it("shows All and the filtered role while the visible set is still loading", () => {
    const narrowed = visibleSet(
      [IC, MANAGER_CHIP],
      [
        [MANAGER, "Ada Example", IC],
        [REPORT, "Bea Example", MANAGER_CHIP],
      ],
    );
    narrowed.role = IC;
    narrowed.people = [narrowed.people[0]!];
    mocks.filtered = loaded(narrowed);
    mocks.roster = { data: null, isPending: true, isError: false, error: null };
    portalRouter.set({ role: IC_ROLE });
    render(<ScoringScreen person={MANAGER} />);

    expect(chipLabels()).toEqual(["All", "IC"]);
    expect(screen.getByText("Ada Example")).toBeInTheDocument();
    expect(screen.queryByText("Bea Example")).not.toBeInTheDocument();
  });

  it("drops a role filter that matches nobody and shows the visible set", async () => {
    const full = visibleSet(
      [IC, MANAGER_CHIP, PM],
      [
        [MANAGER, "Ada Example", IC],
        [REPORT, "Bea Example", MANAGER_CHIP],
      ],
    );
    const empty: ScoreList = { ...full, role: PM, people: [], scored: 0 };
    mocks.roster = loaded(full);
    mocks.filtered = loaded(empty);
    portalRouter.set({ role: PM_ROLE });
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("Ada Example")).toBeInTheDocument();
    expect(screen.getByText("Bea Example")).toBeInTheDocument();
    expect(screen.queryByText("Nobody is scored in this role.")).not.toBeInTheDocument();
    expect(chipLabels()).toEqual(["All", "IC", "Manager"]);
    await waitFor(() => expect(portalRouter.search.role).toBeUndefined());
  });

  it("waits for the visible set when a role filter matches nobody", async () => {
    const empty = list();
    empty.role = IC;
    empty.people = [];
    mocks.filtered = loaded(empty);
    mocks.roster = { data: null, isPending: true, isError: false, error: null };
    portalRouter.set({ role: IC_ROLE });
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("Loading scores.")).toBeInTheDocument();
    expect(screen.queryByText("Nobody is scored in this role.")).not.toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
    await waitFor(() => expect(portalRouter.search.role).toBeUndefined());
  });

  it("keeps a chip for a role that people hold only as an additional role while its filter is on", () => {
    const full = visibleSet(
      [IC, MANAGER_CHIP, PM],
      [
        [MANAGER, "Ada Example", IC],
        [REPORT, "Bea Example", IC],
      ],
    );
    const narrowed: ScoreList = {
      ...full,
      role: MANAGER_CHIP,
      people: [{ ...full.people[1]!, is_additional: true }],
    };
    mocks.roster = loaded(full);
    mocks.filtered = loaded(narrowed);
    portalRouter.set({ role: MANAGER_ROLE });
    render(<ScoringScreen person={MANAGER} />);

    expect(chipLabels()).toEqual(["All", "IC", "Manager"]);
    expect(screen.getByRole("tab", { name: "Manager" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByText("Bea Example")).toBeInTheDocument();
  });

  it("keeps the Main role column under a role filter and shows the main role of each person there", () => {
    const full = visibleSet(
      [IC, MANAGER_CHIP],
      [
        [MANAGER, "Ada Example", MANAGER_CHIP],
        [REPORT, "Bea Example", IC],
        ["00000000-0000-4000-8000-000000000003", "Cy Example", IC],
      ],
    );
    const narrowed: ScoreList = {
      ...full,
      role: MANAGER_CHIP,
      people: [
        full.people[0]!,
        { ...full.people[1]!, is_additional: true },
        { ...full.people[2]!, main_role: null, is_additional: true },
      ],
    };
    mocks.roster = loaded(full);
    mocks.filtered = loaded(narrowed);
    portalRouter.set({ role: MANAGER_ROLE });
    render(<ScoringScreen person={MANAGER} />);

    const cells = (name: string) => within(screen.getByText(name).closest("tr")!).getAllByRole("cell");

    expect(screen.getByRole("columnheader", { name: "Main role" })).toBeInTheDocument();
    expect(cells("Ada Example")[0]).toHaveTextContent(/^Ada Example$/);
    expect(cells("Ada Example")[1]).toHaveTextContent(/^Manager$/);
    expect(cells("Bea Example")[0]).toHaveTextContent(/^Bea Example$/);
    expect(cells("Bea Example")[1]).toHaveTextContent(/^IC$/);
    expect(cells("Cy Example")[1]).toHaveTextContent(/^—$/);
  });

  it("names the column Main role when no role filter is on", () => {
    mocks.roster = loaded(
      visibleSet(
        [IC, MANAGER_CHIP],
        [
          [MANAGER, "Ada Example", MANAGER_CHIP],
          [REPORT, "Bea Example", IC],
        ],
      ),
    );
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("columnheader", { name: "Main role" })).toBeInTheDocument();
    expect(screen.queryByRole("columnheader", { name: "Role" })).not.toBeInTheDocument();
  });

  it("shows All and the filtered role when nobody in the visible set has a main role", () => {
    const full = visibleSet(
      [IC, MANAGER_CHIP],
      [
        [MANAGER, "Ada Example", IC],
        [REPORT, "Bea Example", IC],
      ],
    );
    full.people = full.people.map((person) => ({ ...person, main_role: null }));
    const narrowed: ScoreList = {
      ...full,
      role: MANAGER_CHIP,
      people: [{ ...full.people[1]!, is_additional: true }],
    };
    mocks.roster = loaded(full);
    mocks.filtered = loaded(narrowed);
    portalRouter.set({ role: MANAGER_ROLE });
    render(<ScoringScreen person={MANAGER} />);

    expect(chipLabels()).toEqual(["All", "Manager"]);
  });

  it("shows All and the filtered role when the visible set fails to load", () => {
    const narrowed = visibleSet([IC, MANAGER_CHIP], [[MANAGER, "Ada Example", IC]]);
    narrowed.role = IC;
    mocks.filtered = loaded(narrowed);
    mocks.roster = { data: null, isPending: false, isError: true, error: new Error("boom") };
    portalRouter.set({ role: IC_ROLE });
    render(<ScoringScreen person={MANAGER} />);

    expect(chipLabels()).toEqual(["All", "IC"]);
    expect(screen.getByText("Ada Example")).toBeInTheDocument();
  });

  it("keeps a role filter whose holders have no score and shows each holder as not scored", () => {
    const full = visibleSet(
      [IC, MANAGER_CHIP],
      [
        [MANAGER, "Ada Example", IC],
        [REPORT, "Bea Example", MANAGER_CHIP],
      ],
    );
    const holders: ScoreList = {
      ...full,
      role: MANAGER_CHIP,
      formula_version: null,
      show_ranks: false,
      scored: 0,
      median: null,
      people: [
        {
          ...full.people[1]!,
          scored: false,
          score: null,
          band: null,
          rank: null,
          delta: null,
        },
      ],
    };
    mocks.roster = loaded(full);
    mocks.filtered = loaded(holders);
    portalRouter.set({ role: MANAGER_ROLE });
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("tab", { name: "Manager" })).toHaveAttribute("aria-selected", "true");
    const holder = screen.getByRole("row", { name: /Bea Example/ });
    expect(within(holder).getByText("Not scored")).toBeInTheDocument();
    expect(screen.queryByText("Ada Example")).not.toBeInTheDocument();
    expect(screen.queryByText("Nobody is scored in this role.")).not.toBeInTheDocument();
    expect(portalRouter.search.role).toBe(MANAGER_ROLE);
    expect(portalRouter.navigations).toEqual([]);
  });

  it("replaces the history entry when it drops a role filter that matches nobody", async () => {
    const full = visibleSet(
      [IC, MANAGER_CHIP, PM],
      [
        [MANAGER, "Ada Example", IC],
        [REPORT, "Bea Example", MANAGER_CHIP],
      ],
    );
    mocks.roster = loaded(full);
    mocks.filtered = loaded({ ...full, role: PM, people: [], scored: 0 });
    portalRouter.set({ role: PM_ROLE });
    render(<ScoringScreen person={MANAGER} />);

    await waitFor(() => expect(portalRouter.search.role).toBeUndefined());
    expect(portalRouter.navigations.at(-1)).toMatchObject({ replace: true });
  });

  it("shows the load error and no empty text when the list fails", () => {
    mocks.list = { data: null, isPending: false, isError: true, error: new Error("boom") };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("The scores could not be loaded.")).toBeInTheDocument();
    expect(screen.queryByText("Nobody is scored in this role.")).not.toBeInTheDocument();
  });

  it("shows a role that does not exist as not found, not as an empty role", () => {
    mocks.list = { data: null, isPending: false, isError: true, error: new CustomApiError(404, {}) };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("This role was not found.")).toBeInTheDocument();
    expect(screen.queryByText("Nobody is scored in this role.")).not.toBeInTheDocument();
    expect(screen.queryByText(/No score yet/)).not.toBeInTheDocument();
  });

  it("shows a percent metric as a whole percent in the score pillars", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const percent = detail();
    percent.person.pillars[0].metrics[0] = {
      ...percent.person.pillars[0].metrics[0],
      unit: "%",
      raw: 25.08,
      median: 19.6,
    };
    mocks.detail = loaded(percent);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));

    expect(screen.getByTestId("scoring-metric-row")).toHaveTextContent(/^Review wait — 25% · Median 20%100% of pillar$/);
  });

  it("opens a pillar's metrics as plain lines, not a table", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    const flow = screen.getByRole("button", { name: /Flow/ });
    expect(flow).toHaveAttribute("aria-expanded", "false");
    await user.click(flow);

    expect(flow).toHaveAttribute("aria-expanded", "true");
    const metrics = within(screen.getByRole("list", { name: "Flow metrics" }));
    expect(metrics.getAllByRole("listitem")).toHaveLength(1);
    expect(screen.queryByRole("table", { name: "Flow metrics" })).not.toBeInTheDocument();
    expect(screen.queryByText("You")).not.toBeInTheDocument();
  });

  it("colours a metric value by whether it is better than the median", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const better = detail();
    better.person.pillars[0].metrics[0] = { ...better.person.pillars[0].metrics[0], raw: 0.1, median: 0.2 };
    mocks.detail = loaded(better);
    const { unmount } = render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    expect(screen.getByText("0.1 share")).toHaveClass("text-success");
    unmount();

    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);
    await user.click(screen.getByRole("button", { name: /Flow/ }));
    expect(screen.getByText("0.43 share")).toHaveClass("text-destructive");
  });

  it("shows a median without trailing zeros", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const half = detail();
    half.person.pillars[0].metrics[0] = { ...half.person.pillars[0].metrics[0], unit: "PRs", raw: 66, median: 68.5 };
    mocks.detail = loaded(half);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));

    expect(screen.getByTestId("scoring-metric-row")).toHaveTextContent("Median 68.5 PRs");
  });

  it("compares each metric with the median of the people the viewer can see", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));

    expect(screen.getByTestId("scoring-metric-row")).toHaveTextContent(/^Review wait — 0.43 share · Median 0.2 share100% of pillar$/);
    expect(
      screen.getByText("What the score is made of. Open a pillar to compare its metrics with the median of the 2 scored people in the role."),
    ).toBeInTheDocument();
    expect(screen.queryByText(/team median/)).not.toBeInTheDocument();
  });

  it("says when a score has not been published", () => {
    mocks.list = { data: null, isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);
    expect(screen.getByText(/No score yet/)).toBeInTheDocument();
  });

  it("shows a zero count in normal text and no points in the calculation", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const zero = detail();
    zero.person.pillars[0].metrics[0] = {
      ...zero.person.pillars[0].metrics[0],
      label: "Stories delivered",
      unit: "stories",
      raw: 0,
      median: 0,
      percentile: 0,
      better: "more",
      applicable: true,
      share: 100,
      no_value: "zero",
    };
    mocks.detail = loaded(zero);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    const value = within(screen.getByTestId("scoring-metric-row")).getByText("0 stories");
    expect(value).not.toHaveClass("bg-amber-100");

    await user.click(screen.getByRole("button", { name: "How it was calculated" }));
    expect(screen.getByText("0 · no points")).toBeInTheDocument();
  });

  it("shows a redistributed share with one decimal and the old weight", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const flow = detail();
    const base = flow.person.pillars[0].metrics[0]!;
    flow.person.pillars[0].applicable = true;
    flow.person.pillars[0].share = 10;
    flow.person.pillars[0].metrics = [
      { ...base, metric_id: "merge", label: "PR merge rate", raw: null, applicable: false, share: null, weight: 45 },
      { ...base, metric_id: "stale", label: "Stale in progress", weight: 25, share: 45.5, applicable: true },
      { ...base, metric_id: "cycle", label: "PR cycle time p75", weight: 25, share: 45.5, applicable: true },
      { ...base, metric_id: "logged", label: "Logged time", weight: 5, share: 9.1, applicable: true, unit: "h", raw: 20 },
    ];
    mocks.detail = loaded(flow);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    const rows = screen.getAllByTestId("scoring-metric-row");
    expect(within(rows[1]!).getByTestId("scoring-metric-weight")).toHaveTextContent("45.5% of pillar (was 25%)");
    expect(within(rows[2]!).getByTestId("scoring-metric-weight")).toHaveTextContent("45.5% of pillar (was 25%)");
    expect(within(rows[3]!).getByTestId("scoring-metric-weight")).toHaveTextContent("9.1% of pillar (was 5%)");
    expect(screen.getByRole("button", { name: /Flow/ })).toHaveTextContent("3 of 4 metrics give a score");
  });

  it("rounds a share of 83.3 and 16.7 and drops a trailing zero", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const flow = detail();
    const base = flow.person.pillars[0].metrics[0]!;
    flow.person.pillars[0].metrics = [
      { ...base, metric_id: "stale", label: "Stale in progress", weight: 25, share: 83.333, applicable: true },
      { ...base, metric_id: "logged", label: "Logged time", weight: 5, share: 16.666, applicable: true },
    ];
    mocks.detail = loaded(flow);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));
    const rows = screen.getAllByTestId("scoring-metric-row");
    expect(within(rows[0]!).getByTestId("scoring-metric-weight")).toHaveTextContent("83.3% of pillar (was 25%)");
    expect(within(rows[1]!).getByTestId("scoring-metric-weight")).toHaveTextContent("16.7% of pillar (was 5%)");
  });

  it("leaves an n/a metric out of the pillar sum", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const flow = detail();
    const base = flow.person.pillars[0].metrics[0]!;
    flow.person.pillars[0].level = 70;
    flow.person.pillars[0].metrics = [
      { ...base, metric_id: "merge", label: "PR merge rate", applicable: false, share: null, raw: null, percentile: null },
      { ...base, metric_id: "stale", label: "Stale in progress", weight: 25, share: 83.3, percentile: 70, applicable: true },
      { ...base, metric_id: "logged", label: "Logged time", weight: 5, share: 16.7, percentile: 40, applicable: true },
    ];
    mocks.detail = loaded(flow);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: "How it was calculated" }));
    expect(screen.getByText("PR merge rate: n/a")).toBeInTheDocument();
    const share = screen.getByText("n/a · no share");
    expect(share).toBeInTheDocument();
    expect(share).not.toHaveClass("first-letter:uppercase");
    expect(screen.getByText("70 × 83.3% + 40 × 16.7% ≈ 70")).toBeInTheDocument();
  });

  it("shows an n/a pillar and gives its weight to the other pillars", () => {
    portalRouter.set({ focus: REPORT });
    const profile = detail();
    const base = profile.person.pillars[0]!;
    const metric = base.metrics[0]!;
    profile.person.pillars = [
      {
        ...base,
        id: "flow",
        name: "Flow",
        weight: 10,
        applicable: false,
        share: null,
        points: 0,
        band: null,
        metrics: [{ ...metric, applicable: false, share: null, raw: null }],
      },
      {
        ...base,
        id: "delivery",
        name: "Delivery",
        weight: 45,
        applicable: true,
        share: 50,
        metrics: [{ ...metric, metric_id: "stories", applicable: true, share: 100 }],
      },
    ];
    mocks.detail = loaded(profile);
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("button", { name: /Flow/ })).toHaveTextContent("n/a · no metric gives a score");
    expect(within(screen.getByRole("button", { name: /Flow/ })).getByTestId("scoring-pillar-dot")).toHaveClass(
      "bg-muted",
    );
    expect(screen.getByRole("button", { name: /Delivery/ })).toHaveTextContent("50% (was 45%)");
    const changed = screen.getByRole("table");
    expect(changed).toHaveTextContent("n/a");
    expect(changed).toHaveTextContent("50% (was 45%)");
    expect(changed).not.toHaveTextContent("10%");
  });

  it("shows the current share of every pillar when one pillar is n/a", () => {
    portalRouter.set({ focus: REPORT });
    const profile = detail();
    const base = profile.person.pillars[0]!;
    const metric = base.metrics[0]!;
    profile.person.pillars = [
      { ...base, id: "delivery", name: "Delivery", weight: 45, applicable: true, share: 50, points: 10, metrics: [metric] },
      { ...base, id: "quality", name: "Quality", weight: 25, applicable: true, share: 27.777, points: 8, metrics: [{ ...metric, metric_id: "stale" }] },
      { ...base, id: "flow", name: "Flow", weight: 20, applicable: true, share: 22.222, points: 4, metrics: [{ ...metric, metric_id: "hours" }] },
    ];
    profile.person.change = {
      was: 20,
      now: 22,
      total: 2,
      from_this_person: 1,
      from_peers: 1,
      pillars: [
        { id: "delivery", was: 8, now: 10, delta: 2 },
        { id: "quality", was: 7, now: 8, delta: 1 },
        { id: "flow", was: 5, now: 4, delta: -1 },
      ],
    };
    mocks.detail = loaded(profile);
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("button", { name: /Delivery/ })).toHaveTextContent("50% (was 45%)");
    expect(screen.getByRole("button", { name: /Quality/ })).toHaveTextContent("27.8% (was 25%)");
    expect(screen.getByRole("button", { name: /Flow/ })).toHaveTextContent("22.2% (was 20%)");
    const changed = screen.getByRole("table");
    expect(changed).toHaveTextContent("50% (was 45%)");
    expect(changed).toHaveTextContent("27.8% (was 25%)");
    expect(changed).toHaveTextContent("22.2% (was 20%)");
  });

  it("does not call a stored zero no points when the percentile is not zero", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const opened = detail();
    opened.person.pillars[0].metrics[0] = {
      ...opened.person.pillars[0].metrics[0]!,
      raw: 0,
      percentile: 40,
      better: "more",
      no_value: "zero",
      applicable: true,
    };
    mocks.detail = loaded(opened);
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: "How it was calculated" }));
    expect(screen.queryByText("0 · no points")).not.toBeInTheDocument();
  });

  it("shows No data in place of the score and keeps the pillars", () => {
    portalRouter.set({ focus: REPORT });
    const profile = detail();
    profile.person = {
      ...profile.person,
      scored: false,
      score: null,
      band: null,
      rank: null,
      change: null,
      no_data: true,
    };
    profile.scored = 0;
    profile.person.pillars[0].applicable = false;
    profile.additional_roles = [{ id: "manager", name: "Manager", score: null, band: null, no_data: true }];
    mocks.detail = loaded(profile);
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("No data")).toBeInTheDocument();
    expect(screen.queryByText("Not scored")).not.toBeInTheDocument();
    expect(screen.queryByText("No main role, or this role has no formula.")).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Score pillars" })).toBeInTheDocument();
    expect(screen.getByText("Manager · No data")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open the Manager role profile. No data" })).toBeInTheDocument();
    expect(screen.getByText("What the score is made of.")).toBeInTheDocument();
    expect(screen.queryByText(/scored people in the role/)).not.toBeInTheDocument();
    expect(screen.queryByTestId("scoring-total")).not.toBeInTheDocument();
  });

  it("shows No data and an n/a pillar on the list of one role", () => {
    const people = list();
    people.role = { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" };
    people.pillars = [{ id: "flow", name: "Flow", weight: 10 }];
    people.people = [
      {
        ...row(REPORT, "Bea Report", 0, 1, 0),
        scored: false,
        score: null,
        band: null,
        rank: null,
        no_data: true,
        pillars: [{ id: "flow", name: "Flow", points: 0, level: 0, band: null, applicable: false }],
      },
    ];
    mocks.list = { data: people, isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("No data")).toBeInTheDocument();
    expect(screen.queryByText("Not scored")).not.toBeInTheDocument();
    expect(screen.getByText("n/a")).toBeInTheDocument();
  });

  it("shows pillar points and a dash when a person has no column", () => {
    const people = list();
    people.role = { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" };
    people.pillars = [
      { id: "flow", name: "Flow", weight: 10 },
      { id: "care", name: "Care", weight: 90 },
    ];
    people.people = [
      {
        ...row(REPORT, "Bea Report", 12, 1, 0),
        pillars: [{ id: "flow", name: "Flow", points: 12, level: 40, band: "Building" }],
      },
    ];
    mocks.list = { data: people, isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    const cells = within(screen.getByRole("row", { name: /Bea Report/ })).getAllByRole("cell");
    expect(cells.at(-2)).toHaveTextContent("12");
    expect(cells.at(-1)).toHaveTextContent("—");
  });

  it("does not call a zero of a less-is-better metric no points", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const opened = detail();
    opened.person.pillars = [
      {
        id: "flow",
        name: "Flow",
        weight: 100,
        share: 100,
        level: 100,
        points: 100,
        band: "Excellent",
        metrics: [
          {
            ...opened.person.pillars[0]!.metrics[0]!,
            label: "Stale in progress",
            raw: 0,
            better: "less",
            percentile: 100,
            applicable: true,
            share: 100,
          },
        ],
      },
    ];
    mocks.detail = { data: opened, isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /How it was calculated/ }));

    expect(screen.getByText("Less is better")).toBeInTheDocument();
    expect(screen.queryByText("0 · no points")).not.toBeInTheDocument();
  });

  it("does not call a real zero of a not applicable metric no points", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const opened = detail();
    opened.person.pillars = [
      {
        id: "flow",
        name: "Flow",
        weight: 100,
        share: 100,
        level: 40,
        points: 40,
        band: "Developing",
        metrics: [
          {
            ...opened.person.pillars[0]!.metrics[0]!,
            label: "PR merge rate",
            raw: 0,
            better: "more",
            percentile: 0,
            applicable: true,
            share: 100,
            no_value: "not_applicable",
            unit: "%",
          },
        ],
      },
    ];
    mocks.detail = { data: opened, isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /How it was calculated/ }));

    expect(screen.getByText("More is better")).toBeInTheDocument();
    expect(screen.queryByText("0 · no points")).not.toBeInTheDocument();
  });
});
