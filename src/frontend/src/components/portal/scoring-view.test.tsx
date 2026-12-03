// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});

import { portalRouter } from "@/test/portal-router";

import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScoreDetail, ScoreList } from "@/api/scoring-client";
import i18n from "@/i18n";

const mocks = vi.hoisted(() => ({
  list: { data: null as ScoreList | null, isPending: false, isError: false },
  detail: { data: undefined as ScoreDetail | undefined, isPending: false, isError: false, error: null as unknown },
  definitions: {} as Record<string, { description: string | null; explanation: string | null }>,
  personal: [] as Array<{ metric_key: string; description: string | null; explanation: string | null }>,
}));

vi.mock("@/queries/scoring", () => ({
  useScoreList: () => mocks.list,
  useScoreDetail: () => mocks.detail,
}));

vi.mock("@/queries/metric-definitions", () => ({
  useMetricDefinition: (key: string | null) => (key ? (mocks.definitions[key] ?? null) : null),
}));

vi.mock("@/queries/metrics-view", () => ({
  usePersonalMetricDefinitions: () => ({ data: mocks.personal }),
}));

import { ScoringScreen } from "./scoring-view";

const MANAGER = "00000000-0000-4000-8000-000000000001";
const REPORT = "00000000-0000-4000-8000-000000000002";

function list(): ScoreList {
  return {
    run_id: "run-1",
    from: "2026-06-06",
    to: "2026-07-07",
    compare_from: "2026-05-06",
    compare_to: "2026-06-06",
    scoring_version: "1.2",
    config_version: 3,
    show_ranks: true,
    scored: 2,
    median: 50,
    pillars: [{ id: "flow", label: "Flow", weight: 100 }],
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
    band_id: score >= 50 ? "solid" : "developing",
    band_label: score >= 50 ? "Solid" : "Developing",
    rank,
    delta,
    pillars: [{ id: "flow", points: score, level: score, band_id: "solid", band_label: "Solid" }],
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
          label: "Care",
          weight: 40,
          factors: [
            { ...flow.factors[0]!, id: "reviews", label: "Reviews performed", unit: "reviews", weight: 3 },
            { ...flow.factors[0]!, id: "comments", label: "Comments on others", unit: "comments", weight: 1 },
          ],
        },
      ],
    },
  };
}

function detail(): ScoreDetail {
  return {
    run_id: "run-1",
    from: "2026-06-06",
    to: "2026-07-07",
    compare_from: "2026-05-06",
    compare_to: "2026-06-06",
    scoring_version: "1.2",
    config_version: 3,
    show_ranks: true,
    normalization: "org_relative",
    winsor_low: 5,
    winsor_high: 95,
    scored: 2,
    median: 50,
    bands: [
      { id: "building", label: "Building", min: 0 },
      { id: "developing", label: "Developing", min: 30 },
      { id: "solid", label: "Solid", min: 50 },
      { id: "strong", label: "Strong", min: 70 },
    ],
    person: {
      person_id: REPORT,
      name: "Bea Report",
      scored: true,
      score: 40,
      band_id: "developing",
      band_label: "Developing",
      rank: 2,
      pillars: [
        {
          id: "flow",
          label: "Flow",
          weight: 100,
          points: 40,
          level: 40,
          band_id: "developing",
          band_label: "Developing",
          factors: [
            {
              id: "friction",
              label: "Review wait",
              unit: "share",
              raw: 0.43,
              percentile: 40,
              median: 0.2,
              weight: 100,
              direction: "lower_is_better",
              source: { kind: "builtin", metric_key: "git.review_wait_share" },
            },
          ],
        },
      ],
      change: {
        was: 42,
        now: 40,
        total: -2,
        from_you: -6,
        from_team: 4,
        pillars: [{ id: "flow", was: 42, now: 40, delta: -2 }],
      },
      ahead: {
        person_id: MANAGER,
        name: "Ada Manager",
        rank: 1,
        gap: 30,
        pillar_id: "flow",
        pillar_label: "Flow",
        factor_id: "friction",
        factor_label: "Review wait",
        unit: "share",
        you: 0.43,
        them: 0.17,
      },
      context: [
        {
          id: "ai_leverage",
          label: "AI leverage",
          description: "Share of assisted pull requests.",
          format: "percent",
          value: 0,
        },
      ],
    },
  };
}

describe("ScoringScreen", () => {
  beforeEach(async () => {
    portalRouter.reset("/people/manager/team/score");
    mocks.list = { data: list(), isPending: false, isError: false };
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

  it("explains a personal metric with its own description", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const personal = detail();
    personal.person.pillars[0].factors[0] = {
      ...personal.person.pillars[0].factors[0],
      source: { kind: "personal", metric_id: "7b0c3d1e-0000-4000-8000-000000000009" },
    };
    mocks.personal = [
      {
        metric_key: "personal.7b0c3d1e-0000-4000-8000-000000000009",
        description: "Reviews the person left on other people's pull requests.",
        explanation: null,
      },
    ];
    mocks.detail = { data: personal, isPending: false, isError: false, error: null };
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
    old.person.pillars[0].factors[0] = { ...old.person.pillars[0].factors[0], source: null };
    mocks.detail = { data: old, isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Flow/ }));

    expect(screen.queryByRole("button", { name: "About Review wait" })).not.toBeInTheDocument();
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
    expect(screen.getByText(/AI leverage/)).toBeInTheDocument();
    expect(screen.getByText(/context, not scored/)).toBeInTheDocument();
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
    mocks.detail = { data: scored, isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("heading", { name: "Work profile · Bea Report" })).toBeInTheDocument();
    expect(screen.queryByText(/Not enough activity/)).not.toBeInTheDocument();
  });

  it("labels the period like the period bar", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 6, 10));
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("Formula 1.2 · 6 Jun – 6 Jul")).toBeInTheDocument();
    vi.useRealTimers();
  });

  it("names the exact scored window on a person's score", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 6, 10));
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("org-relative · 6 Jun – 6 Jul")).toBeInTheDocument();
    expect(screen.queryByText(/this window/)).not.toBeInTheDocument();
    vi.useRealTimers();
  });

  it("labels the comparison window like the period bar", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 6, 10));
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("6 May – 5 Jun")).toBeInTheDocument();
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

    await user.click(screen.getByRole("button", { name: "About From the team" }));

    expect(await screen.findByText(/because the other people's numbers changed/)).toBeInTheDocument();
  });

  it("explains the person's own part of the change", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: "About From Bea Report" }));

    expect(await screen.findByText(/because Bea Report's own numbers changed/)).toBeInTheDocument();
  });

  it("adds no line under the first-ranked person's score", () => {
    portalRouter.set({ focus: REPORT });
    const first = detail();
    first.person.rank = 1;
    first.person.ahead = null;
    mocks.detail = { data: first, isPending: false, isError: false, error: null };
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

    expect(screen.getByRole("heading", { name: "Work profile · Bea Report" })).toBeInTheDocument();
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
    expect(screen.getByText("A metric with no value drops out, and the other metrics share its weight.")).toBeInTheDocument();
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
    mocks.detail = { data: twoPillars(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    await user.click(screen.getByRole("button", { name: /Care/ }));

    const rows = within(screen.getByRole("list", { name: "Care metrics" })).getAllByTestId("scoring-metric-row");
    expect(within(rows[0]!).getByTestId("scoring-metric-weight")).toHaveTextContent(/^75% of pillar$/);
    expect(within(rows[1]!).getByTestId("scoring-metric-weight")).toHaveTextContent(/^25% of pillar$/);
    expect(screen.queryByTestId("scoring-metric-weight-header")).not.toBeInTheDocument();
  });

  it("counts the metrics of each pillar in the score pillars", () => {
    portalRouter.set({ focus: REPORT });
    mocks.detail = { data: detail(), isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByRole("button", { name: /Flow/ })).toHaveTextContent("100% · 1 metric");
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
    percent.person.pillars[0].factors[0] = { ...percent.person.pillars[0].factors[0], unit: "%", raw: 25.08 };
    mocks.detail = { data: percent, isPending: false, isError: false, error: null };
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
    partial.person.pillars[0].factors = [
      { ...partial.person.pillars[0].factors[0], weight: 30 },
      {
        id: "pickup",
        label: "Pickup time",
        unit: "d",
        raw: 2,
        percentile: 60,
        median: 3,
        weight: 20,
        direction: "lower_is_better",
      },
    ];
    mocks.detail = { data: partial, isPending: false, isError: false, error: null };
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

  it("shows the steps and no scheme for a person who is not scored", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const unscored = detail();
    unscored.person.scored = false;
    unscored.person.score = null;
    unscored.person.pillars = [];
    unscored.person.change = null;
    mocks.detail = { data: unscored, isPending: false, isError: false, error: null };
    render(<ScoringScreen person={MANAGER} />);

    expect(screen.getByText("Formula 1.2")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "How it was calculated" }));

    expect(screen.getByRole("heading", { name: "How it works" })).toBeInTheDocument();
    expect(screen.queryByTestId("scoring-scheme-pillar")).not.toBeInTheDocument();
    expect(screen.queryByTestId("scoring-scheme-result")).not.toBeInTheDocument();
  });

  it("shows a percent metric as a whole percent in the score pillars", async () => {
    const user = userEvent.setup();
    portalRouter.set({ focus: REPORT });
    const percent = detail();
    percent.person.pillars[0].factors[0] = {
      ...percent.person.pillars[0].factors[0],
      unit: "%",
      raw: 25.08,
      median: 19.6,
    };
    mocks.detail = { data: percent, isPending: false, isError: false, error: null };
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
    better.person.pillars[0].factors[0] = { ...better.person.pillars[0].factors[0], raw: 0.1, median: 0.2 };
    mocks.detail = { data: better, isPending: false, isError: false, error: null };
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
    half.person.pillars[0].factors[0] = { ...half.person.pillars[0].factors[0], unit: "PRs", raw: 66, median: 68.5 };
    mocks.detail = { data: half, isPending: false, isError: false, error: null };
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
      screen.getByText("What the score is made of. Open a pillar to compare its metrics with the median of the 2 scored people you can see."),
    ).toBeInTheDocument();
    expect(screen.queryByText(/team median/)).not.toBeInTheDocument();
  });

  it("says when a score has not been published", () => {
    mocks.list = { data: null, isPending: false, isError: false };
    render(<ScoringScreen person={MANAGER} />);
    expect(screen.getByText(/No score yet/)).toBeInTheDocument();
  });
});
