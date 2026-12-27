import { parseISOCalendarDate } from "@/api/period-to-date-range";

import rangeGrains from "./range-grains.json";

export type Grain = "hour" | "day" | "week" | "month";

export interface RangePreset {
  token: string;
  label: string;
  short: string;
}

export const RANGE_PRESETS: readonly RangePreset[] = [
  { token: "PDC", label: "Yesterday", short: "Yday" },
  { token: "P7D", label: "Last 7 days", short: "7d" },
  { token: "P30D", label: "Last 30 days", short: "30d" },
  { token: "PMC", label: "Last month", short: "Month" },
  { token: "PQC", label: "Last quarter", short: "Qtr" },
  { token: "P1Y", label: "Last 365 days", short: "1y" },
  { token: "inf", label: "All time", short: "All" },
] as const;

const LABELS = new Map(RANGE_PRESETS.map(({ token, label }) => [token, label]));

export interface DateInterval {
  from: string;
  to: string;
}

export function toInterval(token: string): DateInterval | undefined {
  const parts = token.split("/");
  if (parts.length !== 2) return undefined;

  const [from, to] = parts;
  if (!parseISOCalendarDate(from) || !parseISOCalendarDate(to)) return undefined;
  if (from >= to) return undefined;

  return { from, to };
}

export function isRangeToken(token: string): boolean {
  return LABELS.has(token) || toInterval(token) !== undefined;
}

export function rangeLabel(token: string): string {
  const preset = LABELS.get(token);
  if (preset) return preset;

  const interval = toInterval(token);
  return interval ? `${interval.from} – ${interval.to}` : token;
}

export function toRangeToken({ from, to }: DateInterval): string {
  return `${from}/${to}`;
}

interface RangeGrains {
  presets: Record<string, Grain>;
  interval_days: { days: number; grain: Grain }[];
}

// INVARIANT: a test of the analytics v3 gear applies the rule of bucketGrain to this table and compares each grain with the service.
const RANGE_GRAINS = rangeGrains as RangeGrains;

const PRESET_GRAINS = new Map(Object.entries(RANGE_GRAINS.presets));

const INTERVAL_GRAINS = RANGE_GRAINS.interval_days;

const DAY_MS = 86_400_000;

export function bucketGrain(range: string): Grain | undefined {
  const preset = PRESET_GRAINS.get(range);
  if (preset) return preset;

  const interval = toInterval(range);
  if (!interval) return undefined;

  const span = (Date.parse(interval.to) - Date.parse(interval.from)) / DAY_MS;
  const edge =
    INTERVAL_GRAINS.find(({ days }) => span <= days) ?? INTERVAL_GRAINS.at(-1);
  return edge?.grain;
}

// INVARIANT: a metric that fixes its grain buckets by it whatever the range, as the service does.
export function dailyBuckets(range: string | undefined, fixed?: Grain): boolean {
  return range !== undefined && (fixed ?? bucketGrain(range)) === "day";
}
