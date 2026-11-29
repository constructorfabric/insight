import { describe, expect, it } from "vitest";

import {
  compareOverTime,
  compareWithBest,
  formatChange,
  formatDelta,
} from "./metrics-compare";

const COUNT = { direction: "higher_is_better", format: "integer", unit: null } as const;
const HOURS_LOWER = { direction: "lower_is_better", format: "decimal", unit: "h" } as const;

describe("compareWithBest", () => {
  it("marks the bigger value best when higher is better, and measures the other from it", () => {
    expect(
      compareWithBest([80, 90], { direction: "higher_is_better", format: "percent", unit: null }),
    ).toEqual([
      { best: false, delta: -10, base: 90 },
      { best: true, delta: null, base: null },
    ]);
  });

  it("marks the smaller value best when lower is better, and measures the other from it", () => {
    expect(compareWithBest([12, 9], HOURS_LOWER)).toEqual([
      { best: false, delta: 3, base: 9 },
      { best: true, delta: null, base: null },
    ]);
  });

  it.each([
    ["a neutral metric", [10, 14], { ...COUNT, direction: "neutral" }],
    ["equal values", [5, 5], COUNT],
    ["a missing value", [7, null], COUNT],
    ["no values", [null, null], COUNT],
    ["values that show the same", [10.04, 9.96], COUNT],
    ["durations that show the same minute", [2.001, 2.002], HOURS_LOWER],
  ] as const)("names no best with %s", (_case, values, result) => {
    expect(compareWithBest(values, result)).toEqual([
      { best: false, delta: null, base: null },
      { best: false, delta: null, base: null },
    ]);
  });
});

describe("formatDelta", () => {
  it.each([
    ["percentage points for a percent", -10, "percent", null, "−10 pp"],
    ["hours alone for a whole number of hours", 3, "decimal", "h", "+3 h"],
    ["minutes alone for less than an hour", -0.05, "decimal", "h", "−3 min"],
    ["minutes alone, with no zero hours, for six minutes", 0.1, "decimal", "h", "+6 min"],
    ["hours and minutes for an hour or more", 1 + 7 / 60, "decimal", "h", "+1 h 7 min"],
    ["0 min for no change in a duration", 0, "decimal", "h", "0 min"],
    ["the unit after the number", 109, "integer", "lines", "+109 lines"],
    ["a bare number with no unit", -40, "integer", null, "−40"],
    ["one decimal for a decimal", 2.5, "decimal", "commits", "+2.5 commits"],
    ["the currency form for a currency", 1234, "currency", "USD", "+$1,234"],
  ] as const)("writes %s", (_case, delta, format, unit, text) => {
    expect(formatDelta(delta, { format, unit })).toBe(text);
  });
});

describe("formatChange", () => {
  it.each([
    ["a rise in percent of the base", 16, 54, "integer", null, "+30%"],
    ["a fall in percent of the base", -10, 20, "integer", "reviews", "−50%"],
    ["a duration in percent of the base", 3, 9, "decimal", "h", "+33%"],
    ["thousands separators for a big change", 125, 10, "integer", null, "+1,250%"],
    ["0% when nothing changed", 0, 371, "integer", null, "0%"],
    ["less than 1% for a change that rounds to 0", 1, 4582, "integer", null, "<1%"],
    ["percentage points for a percent metric", -49, 75, "percent", null, "−49 pp"],
    ["the plain difference when the base is 0", 3, 0, "integer", "tasks", "+3 tasks"],
  ] as const)("writes %s", (_case, delta, base, format, unit, text) => {
    expect(formatChange(delta, base, { format, unit })).toBe(text);
  });
});

describe("compareOverTime", () => {
  it.each([
    ["better when a higher-is-better value rises", 371, 300, COUNT, { delta: 71, base: 300, better: true }],
    ["worse when a higher-is-better value falls", 54, 70, COUNT, { delta: -16, base: 70, better: false }],
    ["better when a lower-is-better value falls", 10, 12, HOURS_LOWER, { delta: -2, base: 12, better: true }],
    ["worse when a lower-is-better value rises", 12, 10, HOURS_LOWER, { delta: 2, base: 10, better: false }],
    ["neither for a neutral metric", 70, 54, { ...COUNT, direction: "neutral" }, { delta: 16, base: 54, better: null }],
    ["neither when the values are equal", 371, 371, COUNT, { delta: 0, base: 371, better: null }],
    ["neither when the values show the same", 10.04, 9.96, COUNT, { delta: 0, base: 10, better: null }],
  ] as const)("measures After from Before, %s", (_case, after, before, result, cell) => {
    expect(compareOverTime(after, before, result)).toEqual(cell);
  });

  it.each([
    ["After", null, 12],
    ["Before", 12, null],
  ] as const)("gives no change when %s has no value", (_case, after, before) => {
    expect(compareOverTime(after, before, COUNT)).toBeNull();
  });
});
