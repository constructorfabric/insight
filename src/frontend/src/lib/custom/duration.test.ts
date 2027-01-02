import { describe, expect, it } from "vitest";

import type { DurationUnit } from "@/api/custom-client";

import { formatValue } from "../../../vendor/gears-frontx-templates/template-dashboard/src-app/mfe_packages/widgets/src/format";
import { durationText } from "./duration";

describe("durationText", () => {
  it.each<[number, DurationUnit, string]>([
    [200, "min", "3h 20m"],
    [45, "s", "45s"],
    [120, "ms", "120ms"],
    [90, "s", "1m 30s"],
    [45.4, "s", "45s"],
    [59.6, "s", "1m"],
    [999.6, "ms", "1s"],
    [0.4, "ms", "0ms"],
    [0, "min", "0m"],
    [3_600_000, "ms", "1h"],
  ])("writes %d %s as %s", (value, unit, text) => {
    expect(durationText(value, unit)).toBe(text);
  });

  it.each<[number, DurationUnit, string]>([
    [52, "h", "52h"],
    [16_078.5, "h", "16,078h 30m"],
    [0.5, "h", "30m"],
    [400, "s", "6m 40s"],
    [983_640, "s", "273h 14m"],
    [2.5, "d", "60h"],
    [86_400, "s", "24h"],
    [0.25, "s", "250ms"],
    [-90, "min", "-1h 30m"],
    [3570, "s", "59m 30s"],
    [3599.6, "s", "1h"],
    [59.5, "min", "59m 30s"],
  ])(
    "writes %d %s in hours at most, never in days, as a FrontX chart does: %s",
    (value, unit, text) => {
      const chart = formatValue(
        value,
        { value_type: "duration", unit, compound: true, compound_max: "h" },
        "en"
      );

      expect(durationText(value, unit)).toBe(text);
      expect(chart).toBe(text);
    }
  );
});
