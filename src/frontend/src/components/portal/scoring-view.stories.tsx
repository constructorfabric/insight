import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, userEvent, within } from "storybook/test";

import type { ScoreDetail, ScoreList, ScoreMetricSource } from "@/api/scoring-client";
import { ScoreDetailView, ScoreListView } from "@/components/portal/scoring-view";
import { roleChoices } from "@/lib/portal/score-role-choices";
import i18n from "@/i18n";
import { handlers } from "@/mocks/handlers";
import { expectHorizontallyContained } from "@/test/storybook/layout";

void i18n.changeLanguage("en");

const MANAGER = "00000000-0000-4000-8000-000000000001";
const REPORT = "00000000-0000-4000-8000-000000000002";
const INDIRECT = "00000000-0000-4000-8000-000000000003";

const LOWER_IS_BETTER = new Set(["stale", "reopened"]);

const LIST: ScoreList = {
  run_id: "run-1",
  from: "2026-09-11",
  to: "2026-12-10",
  compare_from: "2026-06-13",
  compare_to: "2026-09-11",
  formula_version: "2.1",
  show_ranks: true,
  has_reports: true,
  scored: 3,
  median: 61,
  roles: [
    { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" },
    { id: "00000000-0000-4000-8000-0000000000a2", name: "Manager" },
  ],
  role: { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" },
  pillars: [
    { id: "delivery", name: "Delivery", weight: 34 },
    { id: "quality", name: "Quality", weight: 33 },
    { id: "engagement", name: "Engagement", weight: 33 },
  ],
  people: [
    row(MANAGER, "Ada Example", 70, 1, 3, [24, 22, 24]),
    row(REPORT, "Bea Example", 61, 2, 4, [19, 19, 23]),
    row(INDIRECT, "Cio Example", 41, 3, -5, [14, 13, 14]),
  ],
};

function row(
  id: string,
  name: string,
  score: number,
  rank: number,
  delta: number,
  points: number[],
): ScoreList["people"][number] {
  const ids = ["delivery", "quality", "engagement"];
  const names = ["Delivery", "Quality", "Engagement"];
  return {
    person_id: id,
    name,
    scored: true,
    score,
    band: score >= 70 ? "Strong" : score >= 50 ? "Solid" : "Developing",
    rank,
    delta,
    main_role: { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" },
    is_additional: false,
    pillars: ids.map((pillar, index) => ({
      id: pillar,
      name: names[index] ?? pillar,
      points: points[index] ?? 0,
      level: 50,
      band: "Solid",
    })),
  };
}

const DETAIL: ScoreDetail = {
  run_id: "run-1",
  from: "2026-09-11",
  to: "2026-12-10",
  compare_from: "2026-06-13",
  compare_to: "2026-09-11",
  formula_version: "2.1",
  show_ranks: true,
  has_reports: true,
  winsor_low: 5,
  winsor_high: 95,
  scored: 3,
  median: 61,
  bands: [
    { name: "Building", from: 0, to: 29 },
    { name: "Developing", from: 30, to: 49 },
    { name: "Solid", from: 50, to: 69 },
    { name: "Strong", from: 70, to: 100 },
  ],
  roles: [],
  role: null,
  main_role: { id: "00000000-0000-4000-8000-0000000000a1", name: "IC", score: 61, band: "Solid" },
  additional_roles: [
    { id: "00000000-0000-4000-8000-0000000000a2", name: "Manager", score: 70, band: "Strong" },
    { id: "00000000-0000-4000-8000-0000000000a3", name: "Reviewer", score: 54, band: "Solid" },
  ],
  is_additional: false,
  person: {
    person_id: REPORT,
    name: "Bea Example",
    scored: true,
    score: 61,
    band: "Solid",
    rank: 2,
    main_role: { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" },
    is_additional: false,
    pillars: [
      pillar("delivery", "Delivery", 34, 19, 56, "solid", "Solid", [
        ["closed", "Tasks closed", "tasks", 12, 9, 75, 34],
        ["bugs", "Bugs closed", "bugs", 5, 5, 50, 33],
        ["merged", "PRs merged", "PRs", 6, 4, 42, 33],
      ]),
      pillar("quality", "Quality", 33, 19, 56, "solid", "Solid", [
        ["merge_rate", "PR merge rate", "%", 82, 78, 58, 25],
        ["stale", "Stale in progress", "tasks", 2, 3, 67, 25],
        ["reopened", "Tasks reopened", "%", 4, 4, 50, 50],
      ]),
      pillar("engagement", "Engagement", 33, 23, 71, "strong", "Strong", [
        ["reviews", "Reviews performed", "reviews", 18, 12, 67, 40],
        ["comments", "Comments on others", "comments", 25, 20, 75, 50],
        ["logged_time", "Logged time", "h", 120, 118, 50, 5],
        ["ai_days", "AI active days", "days", 40, 31, 83, 5],
      ]),
    ],
    change: {
      was: 57,
      now: 61,
      total: 4,
      from_this_person: 6,
      from_peers: -2,
      pillars: [
        { id: "delivery", was: 17, now: 19, delta: 2 },
        { id: "quality", was: 20, now: 19, delta: -1 },
        { id: "engagement", was: 20, now: 23, delta: 3 },
      ],
    },
  },
};

function pillar(
  id: string,
  label: string,
  weight: number,
  points: number,
  level: number,
  _band: string,
  bandLabel: string,
  metrics: Array<[string, string, string, number, number, number, number]>,
): ScoreDetail["person"]["pillars"][number] {
  return {
    id,
    name: label,
    weight,
    points,
    level,
    band: bandLabel,
    metrics: metrics.map(([factorId, factorLabel, unit, raw, median, percentile, share]) => ({
      metric_id: factorId,
      label: factorLabel,
      unit,
      raw,
      percentile,
      median,
      weight: share,
      better: LOWER_IS_BETTER.has(factorId) ? "less" as const : "more" as const,
    })),
  };
}

const IC_ROLE = { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" };
const MANAGER_ROLE = { id: "00000000-0000-4000-8000-0000000000a2", name: "Manager" };
const PM_ROLE = { id: "00000000-0000-4000-8000-0000000000a3", name: "PM" };

function roster(roles: ScoreList["roles"], people: ScoreList["people"]): ScoreList {
  return {
    ...LIST,
    role: null,
    show_ranks: false,
    pillars: [],
    roles,
    people,
    scored: people.filter((person) => person.scored).length,
    median: null,
  };
}

function member(
  id: string,
  name: string,
  score: number,
  rank: number,
  role: ScoreList["roles"][number],
): ScoreList["people"][number] {
  return { ...row(id, name, score, rank, 0, []), main_role: role, pillars: [] };
}

const FOURTH = "00000000-0000-4000-8000-000000000004";

const ONLY_IC = roster(
  [IC_ROLE, MANAGER_ROLE],
  [
    member(MANAGER, "Ada Example", 70, 1, IC_ROLE),
    member(REPORT, "Bea Example", 70, 2, IC_ROLE),
    member(INDIRECT, "Cio Example", 61, 3, IC_ROLE),
    member(FOURTH, "Dea Example", 44, 4, IC_ROLE),
  ],
);

const IC_AND_MANAGER = roster(
  [IC_ROLE, MANAGER_ROLE],
  [
    member(MANAGER, "Ada Example", 70, 1, IC_ROLE),
    member(REPORT, "Bea Example", 61, 2, IC_ROLE),
    member(INDIRECT, "Cio Example", 70, 3, MANAGER_ROLE),
    member(FOURTH, "Dea Example", 44, 4, MANAGER_ROLE),
  ],
);

const IC_AND_PM = roster(
  [IC_ROLE, MANAGER_ROLE, PM_ROLE],
  [
    member(MANAGER, "Ada Example", 70, 1, IC_ROLE),
    member(REPORT, "Bea Example", 61, 2, PM_ROLE),
    member(INDIRECT, "Cio Example", 44, 3, IC_ROLE),
    member(FOURTH, "Dea Example", 55, 4, PM_ROLE),
  ],
);

const THREE_ROLES = roster(
  [IC_ROLE, MANAGER_ROLE, PM_ROLE],
  [
    member(MANAGER, "Ada Example", 70, 1, IC_ROLE),
    member(REPORT, "Bea Example", 61, 2, MANAGER_ROLE),
    member(INDIRECT, "Cio Example", 44, 3, PM_ROLE),
    member(FOURTH, "Dea Example", 52, 4, IC_ROLE),
  ],
);

const MANAGER_FILTER: ScoreList = {
  ...THREE_ROLES,
  role: MANAGER_ROLE,
  people: [
    { ...THREE_ROLES.people[1]!, rank: 1 },
    { ...THREE_ROLES.people[0]!, is_additional: true, score: 48, band: "Developing", rank: 2 },
    { ...THREE_ROLES.people[3]!, main_role: null, is_additional: true, score: 39, band: "Developing", rank: 3 },
  ],
  scored: 3,
};

function roleStory(list: ScoreList, visibleSet: ScoreList = list): ListStory {
  return {
    args: { list, roleChoices: roleChoices(list, visibleSet) },
    parameters: { layout: "fullscreen", frameFill: true },
  };
}

const listMeta: Meta<typeof ScoreListView> = {
  title: "Portal/Scoring",
  component: ScoreListView,
  args: { list: LIST, roleChoices: roleChoices(LIST, LIST), onOpen: () => undefined },
  decorators: [
    (Story, context) => {
      const fill = context.parameters.frameFill === true;
      return (
        <div
          style={{
            width: fill ? "100%" : 960,
            background: fill ? "#f4f5f7" : "white",
            minHeight: fill ? "100vh" : undefined,
          }}
        >
          <Story />
        </div>
      );
    },
  ],
};

export default listMeta;

type ListStory = StoryObj<typeof ScoreListView>;

export const ManagerList: ListStory = {};

export const OnlyIc: ListStory = roleStory(ONLY_IC);

export const IcAndManager: ListStory = roleStory(IC_AND_MANAGER);

export const IcAndPm: ListStory = roleStory(IC_AND_PM);

export const ThreeRoles: ListStory = roleStory(THREE_ROLES);

export const AdditionalRoleFilter: ListStory = roleStory(MANAGER_FILTER, THREE_ROLES);

export const PersonScore: ListStory = {
  render: () => (
    <ScoreDetailView detail={DETAIL} pending={false} error={false} onBack={() => undefined} />
  ),
};

export const AdditionalRole: ListStory = {
  render: () => (
    <ScoreDetailView
      detail={{
        ...DETAIL,
        is_additional: true,
        role: { id: "00000000-0000-4000-8000-0000000000a2", name: "Manager" },
      }}
      pending={false}
      error={false}
      onBack={() => undefined}
    />
  ),
};

function withMetric(
  label: string,
  patch: Partial<ScoreDetail["person"]["pillars"][number]["metrics"][number]>,
): ScoreDetail {
  const detail: ScoreDetail = structuredClone(DETAIL);
  const metric = detail.person.pillars[0]!.metrics[0]!;
  detail.person.pillars = [
    {
      ...detail.person.pillars[0]!,
      metrics: [{ ...metric, label, ...patch }],
    },
  ];
  return detail;
}

const METRIC_KEYS: Record<string, string> = {
  closed: "tasks.closed",
  bugs: "tasks.bugs_fixed",
  merged: "git.prs_merged",
  merge_rate: "git.merge_rate",
  stale: "tasks.stale_in_progress",
  reopened: "tasks.reopen_rate",
  reviews: "git.reviews_performed",
  comments: "git.pr_comments_on_others",
  logged_time: "tasks.logged_hours",
};

function builtinSource(metricId: string): ScoreMetricSource | null {
  const key = METRIC_KEYS[metricId];
  return key ? { kind: "builtin", metric_key: key } : null;
}

const PHONE_DETAIL: ScoreDetail = {
  ...DETAIL,
  person: {
    ...DETAIL.person,
    pillars: DETAIL.person.pillars.map((item) => ({
      ...item,
      metrics: item.metrics.map((metric) => ({
        ...metric,
        share: metric.metric_id === "ai_days" ? 9.1 : metric.weight,
        source: builtinSource(metric.metric_id),
      })),
    })),
  },
};

export const PersonScoreOnPhone: ListStory = {
  tags: ["test"],
  globals: { viewport: { value: "mobile1", isRotated: false } },
  parameters: { layout: "fullscreen", frameFill: true, msw: { handlers } },
  render: () => (
    <ScoreDetailView detail={PHONE_DETAIL} pending={false} error={false} onBack={() => undefined} />
  ),
  play: async ({ canvas, canvasElement }) => {
    for (const name of [/Delivery/, /Quality/, /Engagement/, "How it was calculated"]) {
      await userEvent.click(canvas.getByRole("button", { name }));
    }

    await canvas.findAllByRole("button", { name: "About Comments on others" });

    for (const section of canvasElement.querySelectorAll("section")) {
      const drawn = [...section.querySelectorAll("*")].filter((element) => element.getClientRects().length > 0);

      expectHorizontallyContained(section, drawn, (element) => element.textContent ?? "");
    }
  },
};

export const ZeroAtZero: ListStory = {
  tags: ["test"],
  render: () => (
    <ScoreDetailView
      detail={withMetric("Stories delivered", {
        raw: 0,
        median: 0,
        percentile: 0,
        better: "more",
        applicable: true,
        share: 100,
        unit: "stories",
        no_value: "zero",
      })}
      pending={false}
      error={false}
      onBack={() => undefined}
    />
  ),
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await userEvent.click(canvas.getByRole("button", { name: /Delivery/ }));
    const value = within(canvas.getByTestId("scoring-metric-row")).getByText("0 stories");
    await expect(value).not.toHaveClass("bg-amber-100");
  },
};

export const NotApplicableMetric: ListStory = {
  tags: ["test"],
  render: () => (
    <ScoreDetailView
      detail={withMetric("PR merge rate", {
        raw: null,
        percentile: null,
        applicable: false,
        share: null,
      })}
      pending={false}
      error={false}
      onBack={() => undefined}
    />
  ),
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await userEvent.click(canvas.getByRole("button", { name: /Delivery/ }));
    const value = canvas.getByRole("button", { name: "n/a" });
    const describedBy = value.getAttribute("aria-describedby");
    await expect(describedBy).toBeTruthy();
    await expect(canvasElement.querySelector(`[id="${describedBy}"]`)).toHaveTextContent(
      "Nothing to measure in this period. This metric gives no score. Its share goes to the other metrics of the pillar.",
    );
  },
};

export const NotApplicablePillar: ListStory = {
  tags: ["test"],
  render: () => {
    const detail = withMetric("PR merge rate", { raw: null, applicable: false, share: null, percentile: null });
    detail.person.pillars[0] = { ...detail.person.pillars[0]!, applicable: false, share: null, points: 0, band: null };
    return <ScoreDetailView detail={detail} pending={false} error={false} onBack={() => undefined} />;
  },
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(canvas.getByRole("button", { name: /Delivery/ })).toHaveTextContent("n/a · 1 metric");
  },
};

export const NoData: ListStory = {
  tags: ["test"],
  render: () => {
    const detail = structuredClone(DETAIL);
    detail.person = { ...detail.person, scored: false, score: null, band: null, rank: null, change: null, no_data: true };
    return <ScoreDetailView detail={detail} pending={false} error={false} onBack={() => undefined} />;
  },
  play: async ({ canvasElement }) => {
    const canvas = within(canvasElement);
    await expect(canvas.getByText("No data")).toBeInTheDocument();
    await expect(canvas.queryByText("Not scored")).not.toBeInTheDocument();
  },
};

export const NotScored: ListStory = {
  render: () => (
    <ScoreDetailView
      detail={{
        ...DETAIL,
        main_role: null,
        additional_roles: [],
        person: {
          ...DETAIL.person,
          scored: false,
          score: null,
          band: null,
          rank: null,
          change: null,
          pillars: [],
        },
      }}
      pending={false}
      error={false}
      onBack={() => undefined}
    />
  ),
};
