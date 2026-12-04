import type { ValueFormat } from '@gears-frontx/frontx-dashboard-root/contract';

import { formatValue } from '../format';

/**
 * The tick text of a value axis, as the radar and the waterfall charts write it: the number in compact notation,
 * formatted by `value_format` without the unit word a plain number carries (`unit_label`), which the tooltip and the
 * data view write. A percent, a currency and a duration keep their unit, which the number format writes into the
 * number itself (12%, $1.2K, 26 hr).
 */
export function compactTick(value_format: ValueFormat | undefined, locale: string) {
  const bare = value_format ? { ...value_format, unit_label: undefined } : undefined;
  return (value: number) => durationZeroTick(value, value_format, locale) ?? formatValue(value, bare, locale, 'compact');
}

/**
 * The tick text of 0 on a duration axis: a bare 0, as a zero has no unit to show, and the unit of a smaller part (0m on
 * an hours axis) would read as the axis unit. Null for any other tick, which keeps its unit.
 */
export function durationZeroTick(value: number, value_format: ValueFormat | undefined, locale: string): string | null {
  return value === 0 && value_format?.value_type === 'duration' ? formatValue(0, undefined, locale) : null;
}

const UNIT_MS: Record<string, number> = { ms: 1, s: 1_000, min: 60_000, h: 3_600_000, d: 86_400_000 };

const DAY_MS = 86_400_000;

// The whole steps of a duration axis, in milliseconds: 1, 2 and 5 of a power of ten below a second, then the seconds,
// minutes and hours a clock reads, then 1, 2 and 5 of a power of ten of days.
const CLOCK_STEPS_MS = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1_000, 2_000, 5_000, 10_000, 15_000, 30_000, 60_000, 120_000, 300_000, 600_000, 900_000, 1_800_000, 3_600_000, 7_200_000, 10_800_000, 14_400_000, 21_600_000, 28_800_000, 43_200_000];

// A duration axis has at most this many steps between its first and its last tick.
const MOST_DURATION_STEPS = 5;

/** The step after `step` milliseconds on a duration axis. */
const nextStepOf = (step: number) => {
  const clock = CLOCK_STEPS_MS.find((candidate) => candidate > step);
  if (clock !== undefined) return clock;
  const days = step / DAY_MS;
  const power = 10 ** Math.floor(Math.log10(days));
  const lead = Math.round(days / power);
  return (lead === 1 ? 2 : lead === 2 ? 5 : 10) * power * DAY_MS;
};

/**
 * The ticks of a duration axis from `low` to `high`, in the unit of `value_format`: whole steps of the duration, such
 * as 15 minutes or 2 hours, the fewest that leave at most five steps, so no tick reads like 51m or 6m 40s. Null for a
 * value that is not a duration, and for a span of one point or beyond the largest number, which the chart ticks itself.
 */
export function durationTicks(low: number, high: number, value_format: ValueFormat | undefined): number[] | null {
  if (value_format?.value_type !== 'duration' || !Object.hasOwn(UNIT_MS, value_format.unit)) return null;
  const unit = UNIT_MS[value_format.unit];
  const from = low * unit;
  const to = high * unit;
  if (!Number.isFinite(from) || !Number.isFinite(to) || !(from < to)) return null;
  let step = CLOCK_STEPS_MS[0];
  while (Math.ceil(to / step) - Math.floor(from / step) > MOST_DURATION_STEPS) step = nextStepOf(step);
  const first = Math.floor(from / step);
  const count = Math.ceil(to / step) - first;
  return Array.from({ length: count + 1 }, (_, index) => ((first + index) * step) / unit);
}

// A cut tick keeps this many characters, its ellipsis included, so a name this short (a YYYY-MM-DD date, a month) stays whole.
const MIN_CUT_TICK = 10;

/** A text cut to `length` characters, the last of them an ellipsis; a text no longer than that stays whole. */
function cut(text: string, length: number) {
  const characters = Array.from(text);
  return characters.length > length ? `${characters.slice(0, length - 1).join('')}…` : text;
}

/**
 * The tick text of each category label for a room of `room` characters: a longer label is cut with an ellipsis, to no
 * fewer than MIN_CUT_TICK characters, and kept longer where a shorter cut would make two different labels read alike.
 * A `bounded` room never grows: two labels that read alike at its length stay alike, and their tooltips name them.
 * A text not among the labels stays whole.
 */
export function cutTicks(labels: string[], room: number, bounded = false): (text: string) => string {
  const distinct = [...new Set(labels)];
  for (let length = Math.max(MIN_CUT_TICK, Math.floor(room)); ; length += 1) {
    const cuts = new Map(distinct.map((label) => [label, cut(label, length)]));
    if (bounded || new Set(cuts.values()).size === distinct.length) return (text) => cuts.get(text) ?? text;
  }
}
