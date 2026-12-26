import { http, HttpResponse } from "msw";

import { BASE } from "@/api/custom-client";
import type {
  ScoreDetail,
  ScoreList,
  ScorePerson,
  ScorePillar,
  ScorePillarHead,
  ScorePillarPoints,
  ScoreRole,
  ScoreRow,
} from "@/api/scoring-client";

import { MOCK_SESSION } from "./mock-session";
import { PEOPLE, type MockPerson } from "./registry";

const IC: ScoreRole = { id: "00000000-0000-4000-8000-0000000000a1", name: "IC" };
const MANAGER: ScoreRole = { id: "00000000-0000-4000-8000-0000000000a2", name: "Manager" };
const FROM = "2026-09-11";
const TO = "2026-12-10";

const PILLAR_HEADS: ScorePillarHead[] = [
  { id: "flow", name: "Flow", weight: 60 },
  { id: "care", name: "Care", weight: 40 },
];

function roleOf(person: MockPerson): ScoreRole {
  return person.is_lead ? MANAGER : IC;
}

function scoreOf(person: MockPerson): number {
  return 40 + (person.name.length % 40);
}

function bandOf(score: number): string {
  return score >= 70 ? "Strong" : "Solid";
}

function pillarPoints(person: MockPerson): ScorePillarPoints[] {
  const score = scoreOf(person);
  return PILLAR_HEADS.map((pillar) => ({
    id: pillar.id,
    name: pillar.name,
    points: Math.round((score * pillar.weight) / 100),
    level: score,
    band: bandOf(score),
  }));
}

function detailPillars(person: MockPerson): ScorePillar[] {
  const score = scoreOf(person);
  return [
    {
      id: "flow",
      name: "Flow",
      weight: 60,
      points: Math.round(score * 0.6),
      level: score,
      band: bandOf(score),
      metrics: [
        {
          metric_id: "prs",
          label: "PRs merged",
          unit: "count",
          raw: 8 + (person.name.length % 5),
          percentile: score,
          median: 6,
          weight: 60,
          better: "more",
          source: { kind: "builtin", metric_key: "git.default_branch_prs_merged" },
        },
        {
          metric_id: "wait",
          label: "Review wait",
          unit: "share",
          raw: 0.2,
          percentile: score,
          median: 0.25,
          weight: 40,
          better: "less",
          source: { kind: "builtin", metric_key: "git.review_wait_share" },
        },
      ],
    },
    {
      id: "care",
      name: "Care",
      weight: 40,
      points: Math.round(score * 0.4),
      level: score,
      band: bandOf(score),
      metrics: [
        {
          metric_id: "reviews",
          label: "Reviews performed",
          unit: "reviews",
          raw: 4 + (person.name.length % 3),
          percentile: score,
          median: 3,
          weight: 100,
          better: "more",
          source: { kind: "builtin", metric_key: "git.reviews_performed" },
        },
      ],
    },
  ];
}

function rowOf(person: MockPerson, rank: number): ScoreRow {
  const score = scoreOf(person);
  return {
    person_id: person.person_id,
    name: person.name,
    scored: true,
    score,
    band: bandOf(score),
    rank,
    delta: 1,
    main_role: roleOf(person),
    is_additional: false,
    pillars: pillarPoints(person),
  };
}

function ranked(people: MockPerson[]): ScoreRow[] {
  return [...people]
    .sort((left, right) => scoreOf(right) - scoreOf(left) || left.name.localeCompare(right.name))
    .map((person, index) => rowOf(person, index + 1));
}

function inSubtree(person: MockPerson, leadId: string): boolean {
  let current = person.supervisor_person_id;
  const seen = new Set<string>();
  while (current) {
    if (current === leadId) return true;
    if (seen.has(current)) return false;
    seen.add(current);
    current = PEOPLE.find((entry) => entry.person_id === current)?.supervisor_person_id ?? null;
  }
  return false;
}

function canSeeScore(viewer: MockPerson, person: MockPerson): boolean {
  return person.person_id === viewer.person_id || inSubtree(person, viewer.person_id);
}

function viewerOf(viewerId: string): MockPerson {
  return PEOPLE.find((person) => person.person_id === viewerId) ?? PEOPLE[0]!;
}

function visibleTo(viewerId: string): MockPerson[] {
  const viewer = viewerOf(viewerId);
  return PEOPLE.filter((person) => canSeeScore(viewer, person));
}

function filteredVisible(role: string | null, viewerId: string): MockPerson[] {
  const visible = visibleTo(viewerId);
  return role ? visible.filter((person) => roleOf(person).id === role) : visible;
}

function listBody(role: string | null, viewerId: string): ScoreList {
  const viewer = viewerOf(viewerId);
  const people = ranked(filteredVisible(role, viewerId));
  const scores = people.map((row) => row.score ?? 0);
  const median =
    scores.length === 0 ? null : [...scores].sort((a, b) => a - b)[Math.floor(scores.length / 2)]!;
  return {
    run_id: "run-mock",
    from: FROM,
    to: TO,
    compare_from: "2026-06-13",
    compare_to: FROM,
    formula_version: "1.0",
    show_ranks: true,
    has_reports: viewer.is_lead,
    scored: people.length,
    median,
    roles: [IC, MANAGER],
    role: role === IC.id ? IC : role === MANAGER.id ? MANAGER : null,
    pillars: PILLAR_HEADS,
    people,
  };
}

function detailBody(personId: string, role: string | null, viewerId: string): ScoreDetail | null {
  const person = PEOPLE.find((entry) => entry.person_id === personId);
  if (!person) return null;
  const list = listBody(role, viewerId);
  const rankedVisible = ranked(filteredVisible(role, viewerId));
  const row =
    rankedVisible.find((entry) => entry.person_id === person.person_id) ??
    ranked(visibleTo(viewerId)).find((entry) => entry.person_id === person.person_id);
  const main = roleOf(person);
  const shown = role === MANAGER.id ? MANAGER : role === IC.id ? IC : main;
  const subject: ScorePerson = {
    person_id: person.person_id,
    name: person.name,
    scored: true,
    score: row?.score ?? scoreOf(person),
    band: row?.band ?? bandOf(scoreOf(person)),
    rank: row?.rank ?? 1,
    main_role: main,
    is_additional: shown.id !== main.id,
    pillars: detailPillars(person),
    change: null,
  };
  return {
    run_id: "run-mock",
    from: FROM,
    to: TO,
    compare_from: "2026-06-13",
    compare_to: FROM,
    formula_version: "1.0",
    show_ranks: true,
    has_reports: list.has_reports,
    winsor_low: 1,
    winsor_high: 99,
    scored: list.scored,
    median: list.median,
    bands: [
      { name: "Solid", from: 0, to: 70 },
      { name: "Strong", from: 70, to: 100 },
    ],
    roles: [IC, MANAGER],
    role: shown,
    main_role: main,
    additional_roles: person.is_lead ? [IC] : [MANAGER],
    is_additional: shown.id !== main.id,
    person: subject,
  };
}

export const scoringHandlers = [
  http.get(`${BASE}/scoring`, ({ request }) => {
    const url = new URL(request.url);
    const role = url.searchParams.get("role");
    const person = url.searchParams.get("person");
    const viewerId = MOCK_SESSION.user;
    if (person) {
      const subject = PEOPLE.find((entry) => entry.person_id === person);
      if (!subject) return HttpResponse.json({ error: "not_found" }, { status: 404 });
      if (!canSeeScore(viewerOf(viewerId), subject)) {
        return HttpResponse.json({ error: "denied" }, { status: 403 });
      }
      const detail = detailBody(person, role, viewerId);
      if (!detail) return HttpResponse.json({ error: "not_found" }, { status: 404 });
      return HttpResponse.json(detail);
    }
    if (role && role !== IC.id && role !== MANAGER.id) {
      return HttpResponse.json({ error: "not_found" }, { status: 404 });
    }
    return HttpResponse.json(listBody(role, viewerId));
  }),
];
