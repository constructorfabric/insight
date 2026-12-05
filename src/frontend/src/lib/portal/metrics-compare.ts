import type { MetricDirection } from "@/api/metric-results-client";
import {
  formatMetricNumber,
  formatMetricValue,
  isClockDuration,
  roundMetricValue,
} from "@/lib/format";
import type { NormalizedMetricResult } from "@/lib/metrics/collection";
import type { PersonTeam } from "@/lib/portal/metrics-view";

type ValueFormat = Pick<NormalizedMetricResult, "format" | "unit">;
type CompareFormat = Pick<NormalizedMetricResult, "direction" | "format" | "unit">;

export interface BestCell {
  best: boolean;
  delta: number | null;
  base: number | null;
}

const PLAIN_BEST: BestCell = { best: false, delta: null, base: null };

function shownValue(value: number, result: ValueFormat): number {
  return isClockDuration(result.format, result.unit)
    ? Math.round(value * 60) / 60
    : roundMetricValue(value, result.format);
}

function shownValues(
  values: ReadonlyArray<number | null>,
  result: ValueFormat,
): Array<number | null> {
  return values.map((value) => (value == null ? null : shownValue(value, result)));
}

function presentOf(values: ReadonlyArray<number | null>): number[] {
  return values.filter((value): value is number => value != null);
}

function rankedBest(present: readonly number[], direction: MetricDirection): number | null {
  if (direction === "neutral" || present.length < 2) return null;

  const best = direction === "lower_is_better" ? Math.min(...present) : Math.max(...present);
  return present.some((value) => value !== best) ? best : null;
}

export function compareWithBest(
  values: ReadonlyArray<number | null>,
  result: CompareFormat,
): BestCell[] {
  const shown = shownValues(values, result);
  const best = rankedBest(presentOf(shown), result.direction);

  return shown.map((value) => {
    if (best == null || value == null) return PLAIN_BEST;
    if (value === best) return { best: true, delta: null, base: null };
    return { best: false, delta: value - best, base: best };
  });
}

export interface OverTimeCell {
  delta: number;
  base: number;
  better: boolean | null;
}

export function compareOverTime(
  after: number | null,
  before: number | null,
  result: CompareFormat,
): OverTimeCell | null {
  if (after == null || before == null) return null;

  const base = shownValue(before, result);
  const delta = shownValue(after, result) - base;
  if (delta === 0 || result.direction === "neutral") return { delta, base, better: null };
  return { delta, base, better: result.direction === "lower_is_better" ? delta < 0 : delta > 0 };
}

export function formatDelta(delta: number, result: ValueFormat): string {
  const sign = delta > 0 ? "+" : delta < 0 ? "−" : "";
  const size = Math.abs(delta);

  if (result.format === "percent") return `${sign}${formatMetricNumber(size, "percent")} pp`;
  return `${sign}${formatMetricValue(size, result.format, result.unit)}`;
}

export function formatChange(delta: number, base: number, result: ValueFormat): string {
  if (result.format === "percent" || base === 0) return formatDelta(delta, result);
  if (delta === 0) return "0%";

  const percent = Math.round((Math.abs(delta) * 100) / Math.abs(base));
  if (percent === 0) return "<1%";

  const sign = delta > 0 ? "+" : "−";
  return `${sign}${formatMetricNumber(percent, "integer")}%`;
}

export function sharedTeam(
  entityIds: readonly string[],
  teams: ReadonlyMap<string, PersonTeam>,
): PersonTeam | null {
  const first = entityIds.length > 0 ? teams.get(entityIds[0]!) : undefined;
  if (!first) return null;

  return entityIds.every((id) => teams.get(id)?.id === first.id) ? first : null;
}

export interface TeamGroup<T> {
  team: PersonTeam | null;
  members: T[];
}

export function groupByTeam<T extends { entityId: string }>(
  people: readonly T[],
  teams: ReadonlyMap<string, PersonTeam>,
): TeamGroup<T>[] {
  const groups = new Map<string | null, TeamGroup<T>>();
  for (const person of people) {
    const team = teams.get(person.entityId) ?? null;
    const group = groups.get(team?.id ?? null);
    if (group) group.members.push(person);
    else groups.set(team?.id ?? null, { team, members: [person] });
  }
  return [...groups.values()];
}
