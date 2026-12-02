import { describe, expect, it } from "vitest";

import type { DurationUnit } from "@/api/custom-client";

import { formatMetricValue } from "@/lib/format";

import { durationText } from "./duration";

describe("durationText", () => {
  it.each<[number, DurationUnit, string]>([
    [200, "min", "3h 20m"],
    [45, "s", "45s"],
    [120, "ms", "120ms"],
    [1.5, "d", "1d 12h"],
    [90, "s", "1m 30s"],
    [45.4, "s", "45s"],
    [59.6, "s", "1m"],
    [999.6, "ms", "1s"],
    [0.4, "ms", "0ms"],
    [0, "min", "0m"],
    [3_600_000, "ms", "1h"],
    [86_400, "s", "1d"],
  ])("writes %d %s as %s", (value, unit, text) => {
    expect(durationText(value, unit)).toBe(text);
  });

  it.each([52, 48, 16_078.517, 23.996, 0.5, 0, -52])(
    "writes %d h as the built-in metrics do, in hours and minutes and never in days",
    (value) => {
      expect(durationText(value, "h")).toBe(
        formatMetricValue(value, "decimal", "h")
      );
    }
  );
});
