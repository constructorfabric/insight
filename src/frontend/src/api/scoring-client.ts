import { BASE, CustomApiError, readJson } from "@/api/custom-client";
import { fetchWithAuth } from "@/api/fetch-with-auth";

export interface ScoreRole {
  id: string;
  name: string;
  score?: number | null;
  band?: string | null;
  no_data?: boolean;
}

export interface ScorePillarHead {
  id: string;
  name: string;
  weight: number;
}

export interface ScorePillarPoints {
  id: string;
  name: string;
  points: number;
  level: number;
  band: string | null;
  applicable?: boolean;
}

export interface ScoreRow {
  person_id: string;
  name: string;
  scored: boolean;
  score: number | null;
  band: string | null;
  rank: number | null;
  delta: number | null;
  main_role: ScoreRole | null;
  is_additional: boolean;
  no_data?: boolean;
  pillars: ScorePillarPoints[];
}

export interface ScoreList {
  run_id: string | null;
  from: string;
  to: string;
  compare_from: string | null;
  compare_to: string | null;
  formula_version: string | null;
  show_ranks: boolean;
  has_reports: boolean;
  scored: number;
  median: number | null;
  roles: ScoreRole[];
  role: ScoreRole | null;
  pillars: ScorePillarHead[];
  people: ScoreRow[];
}

export interface ScoreMetric {
  metric_id: string;
  label: string;
  unit: string | null;
  raw: number | null;
  percentile: number | null;
  median: number | null;
  weight: number;
  better: "more" | "less";
  source?: ScoreMetricSource | null;
  no_value?: "zero" | "not_applicable";
  applicable?: boolean;
  share?: number | null;
}

export type ScoreMetricSource =
  | { kind: "builtin"; metric_key: string }
  | { kind: "personal"; metric_id: string };

export interface ScorePillar {
  id: string;
  name: string;
  weight: number;
  points: number;
  level: number;
  band: string | null;
  applicable?: boolean;
  share?: number | null;
  metrics: ScoreMetric[];
}

export interface ScoreChange {
  was: number;
  now: number;
  total: number;
  from_this_person: number | null;
  from_peers: number | null;
  pillars: Array<{ id: string; was: number; now: number; delta: number }>;
}

export interface ScorePerson {
  person_id: string;
  name: string;
  scored: boolean;
  score: number | null;
  band: string | null;
  rank: number | null;
  main_role: ScoreRole | null;
  is_additional: boolean;
  no_data?: boolean;
  pillars: ScorePillar[];
  change: ScoreChange | null;
}

export interface ScoreBand {
  name: string;
  from: number;
  to: number;
}

export interface ScoreDetail {
  run_id: string | null;
  from: string;
  to: string;
  compare_from: string | null;
  compare_to: string | null;
  formula_version: string | null;
  show_ranks: boolean;
  has_reports: boolean;
  winsor_low: number | null;
  winsor_high: number | null;
  scored: number;
  median: number | null;
  bands: ScoreBand[];
  roles: ScoreRole[];
  role: ScoreRole | null;
  main_role: ScoreRole | null;
  additional_roles: ScoreRole[];
  is_additional: boolean;
  person: ScorePerson;
}

function scoringPath(path: string, role?: string): string {
  if (!role) return path;
  const join = path.includes("?") ? "&" : "?";
  return `${path}${join}role=${encodeURIComponent(role)}`;
}

async function readScore(path: string): Promise<Response> {
  return fetchWithAuth(`${BASE}${path}`);
}

function namesNoRun(body: unknown): boolean {
  if (typeof body !== "object" || body === null) return false;
  const context = (body as { context?: { resource_name?: unknown } }).context;
  return context?.resource_name === "scoring";
}

export async function fetchScoreList(role?: string): Promise<ScoreList | null> {
  const res = await readScore(scoringPath("/scoring", role));
  if (res.status !== 404) return readJson<ScoreList>(res);

  const body: unknown = await res.json().catch(() => null);
  if (!role || namesNoRun(body)) return null;
  throw new CustomApiError(404, body);
}

export async function fetchScoreDetail(personId: string, role?: string): Promise<ScoreDetail> {
  const path = scoringPath(`/scoring?person=${encodeURIComponent(personId)}`, role);
  const res = await readScore(path);
  return readJson<ScoreDetail>(res);
}
