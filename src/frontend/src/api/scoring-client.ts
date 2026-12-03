import { BASE, readJson } from "@/api/custom-client";
import { fetchWithAuth } from "@/api/fetch-with-auth";

export interface ScorePillarHead {
  id: string;
  label: string;
  weight: number;
}

export interface ScorePillarPoints {
  id: string;
  points: number;
  level: number;
  band_id: string;
  band_label: string;
}

export interface ScoreRow {
  person_id: string;
  name: string;
  scored: boolean;
  score: number | null;
  band_id: string | null;
  band_label: string | null;
  rank: number | null;
  delta: number | null;
  pillars: ScorePillarPoints[];
}

export interface ScoreList {
  run_id: string | null;
  from: string;
  to: string;
  compare_from: string | null;
  compare_to: string | null;
  scoring_version: string;
  config_version: number | null;
  show_ranks: boolean;
  scored: number;
  median: number | null;
  pillars: ScorePillarHead[];
  people: ScoreRow[];
}

export interface ScoreFactor {
  id: string;
  label: string;
  unit: string | null;
  raw: number;
  percentile: number;
  median: number | null;
  weight: number | null;
  direction: "higher_is_better" | "lower_is_better" | null;
  source?: ScoreFactorSource | null;
}

export type ScoreFactorSource =
  | { kind: "builtin"; metric_key: string }
  | { kind: "personal"; metric_id: string };

export interface ScorePillar {
  id: string;
  label: string;
  weight: number;
  points: number;
  level: number;
  band_id: string;
  band_label: string;
  factors: ScoreFactor[];
}

export interface ScoreChange {
  was: number;
  now: number;
  total: number;
  from_you: number | null;
  from_team: number | null;
  pillars: Array<{ id: string; was: number; now: number; delta: number }>;
}

export interface ScoreAhead {
  person_id: string;
  name: string;
  rank: number | null;
  gap: number | null;
  pillar_id: string;
  pillar_label: string;
  factor_id: string | null;
  factor_label: string | null;
  unit: string | null;
  you: number | null;
  them: number | null;
}

export interface ScoreContext {
  id: string;
  label: string;
  description: string;
  format: "number" | "percent";
  value: number | null;
}

export interface ScorePerson {
  person_id: string;
  name: string;
  scored: boolean;
  score: number | null;
  band_id: string | null;
  band_label: string | null;
  rank: number | null;
  pillars: ScorePillar[];
  change: ScoreChange | null;
  ahead: ScoreAhead | null;
  context: ScoreContext[];
}

export interface ScoreDetail {
  run_id: string | null;
  from: string;
  to: string;
  compare_from: string | null;
  compare_to: string | null;
  scoring_version: string;
  config_version: number | null;
  show_ranks: boolean;
  normalization: string;
  winsor_low: number | null;
  winsor_high: number | null;
  scored: number;
  median: number | null;
  bands: Array<{ id: string; label: string; min: number }>;
  person: ScorePerson;
}

async function readScore(path: string): Promise<Response> {
  return fetchWithAuth(`${BASE}${path}`);
}

export async function fetchScoreList(): Promise<ScoreList | null> {
  const res = await readScore("/scoring");
  if (res.status === 404) return null;
  return readJson<ScoreList>(res);
}

export async function fetchScoreDetail(personId: string): Promise<ScoreDetail> {
  const res = await readScore(`/scoring?person=${encodeURIComponent(personId)}`);
  return readJson<ScoreDetail>(res);
}
