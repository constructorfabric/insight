import type { DurationUnit } from "@/api/custom-client";

const UNIT_MS: Record<DurationUnit, number> = {
  ms: 1,
  s: 1_000,
  min: 60_000,
  h: 3_600_000,
  d: 86_400_000,
};

const UNIT_LABEL: Record<DurationUnit, string> = {
  ms: "ms",
  s: "s",
  min: "m",
  h: "h",
  d: "d",
};

// INVARIANT: hours are the largest part, so a long duration counts up in hours and never shows days.
const PARTS: readonly [part: DurationUnit, next: DurationUnit | null][] = [
  ["h", "min"],
  ["min", "s"],
  ["s", null],
];

const GROUPED = new Intl.NumberFormat("en");

// INVARIANT: this is the FrontX compound duration with compound_max h that formatOf in frontx-board.ts gives every duration column, so a dialog writes a duration as the chart does.
export function durationText(value: number, unit: DurationUnit): string {
  const ms = Math.abs(value) * UNIT_MS[unit];
  if (Math.round(ms) === 0) return `0${UNIT_LABEL[unit]}`;

  const sign = value < 0 ? "-" : "";
  for (const [part, next] of PARTS) {
    const size = UNIT_MS[part];
    const step = UNIT_MS[next ?? part];
    const rounded = Math.round(ms / step) * step;
    if (rounded < size) continue;

    const whole = Math.floor(rounded / size);
    const rest = Math.round((rounded - whole * size) / step);
    const first = `${sign}${GROUPED.format(whole)}${UNIT_LABEL[part]}`;
    return rest > 0 && next ? `${first} ${rest}${UNIT_LABEL[next]}` : first;
  }

  return `${sign}${Math.round(ms)}ms`;
}
