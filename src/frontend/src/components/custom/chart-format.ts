import type { DurationUnit, MetricResult } from "@/api/custom-client";
import { durationText } from "@/lib/custom/duration";

export type ValueUnit = "" | "%" | DurationUnit;

const COMPACT = new Intl.NumberFormat("en", {
  notation: "compact",
  maximumFractionDigits: 1,
});
const GROUPED = new Intl.NumberFormat("en", {
  maximumFractionDigits: 1,
  signDisplay: "negative",
});
const GROUPED_SMALL = new Intl.NumberFormat("en", {
  maximumFractionDigits: 2,
  signDisplay: "negative",
});
const DAY = new Intl.DateTimeFormat("en", { month: "short", day: "numeric" });
const DAY_IN_YEAR = new Intl.DateTimeFormat("en", {
  month: "short",
  day: "numeric",
  year: "numeric",
});

const TICK_CHARS = 14;

// INVARIANT: these match a value label at its 11 px size; a change of that size changes how far labels thin.
const LABEL_CHAR_PX = 6.8;
const LABEL_LINE_PX = 14;
const LABEL_GAP_PX = 4;

export function compactNumber(value: unknown, unit: ValueUnit = ""): string {
  const number = toNumber(value);
  if (number === null) return blank(value);
  if (unit !== "" && unit !== "%") {
    return number === 0 ? "0" : durationText(number, unit);
  }

  return `${COMPACT.format(number)}${unit}`;
}

export function groupedNumber(value: unknown, unit: ValueUnit = ""): string {
  const number = toNumber(value);
  if (number === null) return blank(value);
  if (unit !== "" && unit !== "%") return durationText(number, unit);

  const format = Math.abs(number) < 10 ? GROUPED_SMALL : GROUPED;
  return `${format.format(number)}${unit}`;
}

export function unitFor(
  result: Pick<MetricResult, "percents" | "units">,
  column: string
): ValueUnit {
  if (result.percents?.includes(column)) return "%";

  return result.units?.[column] ?? "";
}

export function shortDate(value: unknown, withYear = false): string {
  const text = String(value ?? "");
  const match = /^(\d{4})-(\d{2})-(\d{2})/.exec(text);
  if (!match) return text;

  const date = new Date(`${match[1]}-${match[2]}-${match[3]}T00:00:00Z`);
  if (Number.isNaN(date.getTime())) return text;

  return (withYear ? DAY_IN_YEAR : DAY).format(date);
}

export function categoryTick(value: unknown, withYear = false): string {
  const text = String(value ?? "");
  const asDate = shortDate(text, withYear);
  if (asDate !== text) return asDate;

  return text.length > TICK_CHARS ? `${text.slice(0, TICK_CHARS - 1)}…` : text;
}

export function spansYears(values: unknown[]): boolean {
  const years = new Set(
    values
      .map((value) => /^(\d{4})-/.exec(String(value ?? ""))?.[1])
      .filter(Boolean)
  );

  return years.size > 1;
}

export function toNumber(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }

  return null;
}

function blank(value: unknown): string {
  return value === null || value === undefined ? "—" : String(value);
}

export function labelStep(
  longest: number,
  band: number,
  horizontal: boolean
): number {
  const needed =
    (horizontal ? LABEL_LINE_PX : longest * LABEL_CHAR_PX) + LABEL_GAP_PX;

  return band > 0 ? Math.max(1, Math.ceil(needed / band)) : 1;
}
