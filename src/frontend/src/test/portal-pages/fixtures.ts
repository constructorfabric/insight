import { CustomApiError } from "@/api/custom-client";
import type { PeopleListItem } from "@/api/identity-client";
import type { MetricDefinition } from "@/api/metric-definitions-client";
import type {
  MetricRequest,
  MetricResultsRequest,
  MetricResultsResponse,
  MetricResultView,
} from "@/api/metric-results-client";
import type { ScoreDetail, ScoreList } from "@/api/scoring-client";

export const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
export const BOB = "bbbbbbbb-2222-4222-8222-222222222222";
export const DEV = "cccccccc-3333-4333-8333-333333333333";
export const ZOE = "dddddddd-4444-4444-8444-444444444444";
export const MISSING = "eeeeeeee-5555-4555-8555-555555555555";
export const EVE = "ffffffff-6666-4666-8666-666666666666";

export const ENGINEER = "00000000-0000-4000-8000-0000000000a1";
export const MANAGER = "00000000-0000-4000-8000-0000000000a2";
export const UNKNOWN_ROLE = "00000000-0000-4000-8000-00000000dead";

export const FOLDER = "f1";

export function person(id: string, name: string, manager?: PeopleListItem): PeopleListItem {
  const [firstName = name, lastName = null] = name.split(" ");
  const username = name.toLowerCase().replace(" ", ".");

  return {
    person_id: id,
    display_name: name,
    first_name: firstName,
    last_name: lastName,
    username,
    email: `${username}@example.com`,
    attributes: {},
    manager_person_id: manager?.person_id ?? null,
    manager_name: manager?.display_name ?? null,
  };
}

const ann = person(ANN, "Ann Lead");
const bob = person(BOB, "Bob Lead", ann);
const dev = person(DEV, "Dev Report", bob);
const eve = person(EVE, "Eve Report", ann);

export const ANN_ROSTER = [ann, bob, dev];

export function rosterOf(...ids: string[]): PeopleListItem[] {
  return [...ANN_ROSTER, eve].filter((entry) => ids.includes(entry.person_id));
}

const SCORE_RUN = {
  run_id: "run-1",
  from: "2026-09-11",
  to: "2026-12-10",
  compare_from: null,
  compare_to: null,
  formula_version: "1.0",
  show_ranks: true,
  has_reports: true,
  median: 50,
  role: null,
};

const SCORE_ROLES = [
  { id: ENGINEER, name: "Engineer" },
  { id: MANAGER, name: "Manager" },
];

const SCORED_PEOPLE: ScoreList["people"] = [
  {
    person_id: DEV,
    name: "Dev Report",
    scored: true,
    score: 50,
    band: "Solid",
    rank: 1,
    delta: 0,
    main_role: { id: ENGINEER, name: "Engineer" },
    is_additional: false,
    pillars: [],
  },
  {
    person_id: BOB,
    name: "Bob Lead",
    scored: true,
    score: 40,
    band: "Solid",
    rank: 2,
    delta: 0,
    main_role: { id: MANAGER, name: "Manager" },
    is_additional: false,
    pillars: [],
  },
];

export function scoreList(over: Partial<ScoreList> = {}): ScoreList {
  const people = over.people ?? SCORED_PEOPLE;
  return { ...SCORE_RUN, scored: people.length, roles: SCORE_ROLES, pillars: [], people, ...over };
}

export async function scoreListOfRole(roleId?: string): Promise<ScoreList> {
  if (!roleId) return scoreList();

  const role = SCORE_ROLES.find((entry) => entry.id === roleId);
  if (!role) throw new CustomApiError(404, { error: "not_found" });

  return scoreList({
    role,
    people: SCORED_PEOPLE.filter((row) => row.main_role?.id === role.id),
  });
}

export function scoreDetail(over: Partial<ScoreDetail> = {}): ScoreDetail {
  return {
    ...SCORE_RUN,
    winsor_low: 1,
    winsor_high: 99,
    scored: 1,
    bands: [],
    roles: [],
    main_role: null,
    additional_roles: [],
    is_additional: false,
    person: {
      person_id: DEV,
      name: "Dev Report",
      scored: true,
      score: 50,
      band: "Solid",
      rank: 1,
      main_role: null,
      is_additional: false,
      pillars: [],
      change: null,
    },
    ...over,
  };
}

export function metricDefinition(key: string, label = key): MetricDefinition {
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
    dimensions: ["repository"],
    is_enabled: true,
    schema_status: "ok",
    schema_error_code: null,
    first_observed_date: "2026-01-01",
    last_observed_date: "2026-12-01",
  };
}

const RANKED_REPOSITORIES = [
  { name: "acme/web.api", value: 4 },
  { name: "acme/docs", value: 2 },
];

function viewsOf(metric: MetricRequest, personIds: string[]): MetricResultView[] {
  return metric.views.flatMap((request): MetricResultView[] => {
    if (request.view === "period") {
      return [
        { view: "period", values: personIds.map((entity_id) => ({ entity_id, value: 4 })) },
      ];
    }

    if (request.view === "peer") {
      const spread = { target_value: 4, p25: 4, median: 4, p75: 4, min: 4, max: 4, n: 1 };
      return [
        { view: "peer", values: personIds.map((entity_id) => ({ entity_id, ...spread })) },
      ];
    }

    if (request.view === "rollup") {
      const values = RANKED_REPOSITORIES.map(({ name, value }) => ({
        dimensions: [{ key: "repository", value: name, label: name }],
        value,
        contributing_entity_count: 1,
      }));
      return [{ view: "rollup", dimensions: request.dimensions, values }];
    }

    return [];
  });
}

export async function metricResultsOf(body: MetricResultsRequest): Promise<MetricResultsResponse> {
  const personIds = body.entity.type === "person" ? body.entity.ids : [];

  return {
    metrics: body.metrics.map((metric) => ({
      metric_key: metric.metric_key,
      label: metric.metric_key,
      unit: null,
      format: "integer",
      direction: "higher_is_better",
      computation: "sum",
      views: viewsOf(metric, personIds),
    })),
  };
}
