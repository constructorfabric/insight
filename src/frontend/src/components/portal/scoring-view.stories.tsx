import type { Meta, StoryObj } from "@storybook/react-vite";

import type { ScoreDetail, ScoreList } from "@/api/scoring-client";
import { ScoreDetailView, ScoreListView } from "@/components/portal/scoring-view";
import i18n from "@/i18n";

void i18n.changeLanguage("en");

const MANAGER = "00000000-0000-4000-8000-000000000001";
const REPORT = "00000000-0000-4000-8000-000000000002";
const INDIRECT = "00000000-0000-4000-8000-000000000003";

const LOWER_IS_BETTER = new Set(["stale", "reopened"]);

const LIST: ScoreList = {
  run_id: "run-1",
  from: "2026-06-06",
  to: "2026-07-07",
  compare_from: "2026-05-06",
  compare_to: "2026-06-06",
  scoring_version: "2.0",
  config_version: 4,
  show_ranks: true,
  scored: 3,
  median: 61,
  pillars: [
    { id: "delivery", label: "Delivery", weight: 34 },
    { id: "quality", label: "Quality", weight: 33 },
    { id: "engagement", label: "Engagement", weight: 33 },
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
  return {
    person_id: id,
    name,
    scored: true,
    score,
    band_id: score >= 70 ? "strong" : score >= 50 ? "solid" : "developing",
    band_label: score >= 70 ? "Strong" : score >= 50 ? "Solid" : "Developing",
    rank,
    delta,
    pillars: ids.map((pillar, index) => ({
      id: pillar,
      points: points[index] ?? 0,
      level: 50,
      band_id: "solid",
      band_label: "Solid",
    })),
  };
}

const DETAIL: ScoreDetail = {
  run_id: "run-1",
  from: "2026-06-06",
  to: "2026-07-07",
  compare_from: "2026-05-06",
  compare_to: "2026-06-06",
  scoring_version: "2.0",
  config_version: 4,
  show_ranks: true,
  normalization: "org_relative",
  winsor_low: 5,
  winsor_high: 95,
  scored: 3,
  median: 61,
  bands: [
    { id: "building", label: "Building", min: 0 },
    { id: "developing", label: "Developing", min: 30 },
    { id: "solid", label: "Solid", min: 50 },
    { id: "strong", label: "Strong", min: 70 },
  ],
  person: {
    person_id: REPORT,
    name: "Bea Example",
    scored: true,
    score: 61,
    band_id: "solid",
    band_label: "Solid",
    rank: 2,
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
      from_you: 6,
      from_team: -2,
      pillars: [
        { id: "delivery", was: 17, now: 19, delta: 2 },
        { id: "quality", was: 20, now: 19, delta: -1 },
        { id: "engagement", was: 20, now: 23, delta: 3 },
      ],
    },
    ahead: {
      person_id: MANAGER,
      name: "Ada Example",
      rank: 1,
      gap: 9,
      pillar_id: "delivery",
      pillar_label: "Delivery",
      factor_id: "merged",
      factor_label: "PRs merged",
      unit: "PRs",
      you: 6,
      them: 11,
    },
    context: [],
  },
};

function pillar(
  id: string,
  label: string,
  weight: number,
  points: number,
  level: number,
  band: string,
  bandLabel: string,
  factors: Array<[string, string, string, number, number, number, number]>,
): ScoreDetail["person"]["pillars"][number] {
  return {
    id,
    label,
    weight,
    points,
    level,
    band_id: band,
    band_label: bandLabel,
    factors: factors.map(([factorId, factorLabel, unit, raw, median, percentile, share]) => ({
      id: factorId,
      label: factorLabel,
      unit,
      raw,
      percentile,
      median,
      weight: share,
      direction: LOWER_IS_BETTER.has(factorId) ? "lower_is_better" : "higher_is_better",
    })),
  };
}

const listMeta: Meta<typeof ScoreListView> = {
  title: "Portal/Scoring",
  component: ScoreListView,
  args: { list: LIST, onOpen: () => undefined },
  decorators: [
    (Story) => (
      <div style={{ width: 960, background: "white" }}>
        <Story />
      </div>
    ),
  ],
};

export default listMeta;

type ListStory = StoryObj<typeof ScoreListView>;

export const ManagerList: ListStory = {};

export const PersonScore: ListStory = {
  render: () => (
    <ScoreDetailView detail={DETAIL} pending={false} error={false} onBack={() => undefined} />
  ),
};
