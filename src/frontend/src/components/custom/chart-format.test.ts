import { describe, expect, it } from "vitest";

import { formatMetricValue } from "@/lib/format";

import {
  categoryTick,
  compactNumber,
  groupedNumber,
  shortDate,
  spansYears,
  unitFor,
} from "./chart-format";

describe("chart-format", () => {
  it("writes a figure with separators, because someone reads it", () => {
    expect(groupedNumber(163997048)).toBe("163,997,048");
    expect(groupedNumber("24887")).toBe("24,887");
  });

  it("writes an axis tick compactly, because the shape is the point", () => {
    expect(compactNumber(24887)).toBe("24.9K");
    expect(compactNumber(400000)).toBe("400K");
  });

  it("signs a rate as one, and rounds off the float's tail", () => {
    expect(groupedNumber(83.91167192429022, "%")).toBe("83.9%");
    expect(compactNumber(83.91167192429022, "%")).toBe("83.9%");
    expect(groupedNumber(null, "%")).toBe("—");
  });

  it("writes a sum that rounds to nothing as zero, not minus zero", () => {
    expect(groupedNumber(-2.1e-16)).toBe("0");
    expect(groupedNumber(-0.004)).toBe("0");
    expect(groupedNumber(-1.5)).toBe("-1.5");
  });

  it("takes the unit from the metric, which is the only thing that knows", () => {
    expect(unitFor({ percents: ["pass_rate"] }, "pass_rate")).toBe("%");
    expect(unitFor({ percents: ["pass_rate"] }, "runs")).toBe("");
    expect(unitFor({}, "pass_rate")).toBe("");
    expect(unitFor({ units: { lead: "h" } }, "lead")).toBe("h");
    expect(unitFor({ units: { lead: "h" } }, "runs")).toBe("");
  });

  it("writes a duration column as at most two parts, compact or grouped", () => {
    expect(compactNumber(200, "min")).toBe("3h 20m");
    expect(groupedNumber("45", "s")).toBe("45s");
    expect(groupedNumber(null, "ms")).toBe("—");
  });

  it.each(["ms", "s", "min", "h", "d"] as const)(
    "writes the zero tick of a duration axis in %s as a bare 0, which has no unit",
    (unit) => {
      expect(compactNumber(0, unit)).toBe("0");
      expect(compactNumber(-0, unit)).toBe("0");
      expect(compactNumber(90, unit)).not.toBe("90");
    }
  );

  it("writes an hours column as the built-in metrics do, compact or grouped", () => {
    expect(groupedNumber(16_078.517, "h")).toBe(
      formatMetricValue(16_078.517, "decimal", "h")
    );
    expect(compactNumber(52, "h")).toBe(formatMetricValue(52, "decimal", "h"));
  });

  it("leaves a missing number as a dash rather than printing null", () => {
    expect(groupedNumber(null)).toBe("—");
    expect(groupedNumber(undefined)).toBe("—");
  });

  it("keeps text that is not a number", () => {
    expect(groupedNumber("insight/insight")).toBe("insight/insight");
  });

  it.each([
    ["2024-11-23", "Nov 23"],
    ["2024-11-23 00:00:00", "Nov 23"],
    ["2024-11-23 00:00:00.000", "Nov 23"],
  ])(
    "reads %s as a date, whatever time the column carries",
    (value, expected) => {
      expect(shortDate(value)).toBe(expected);
    }
  );

  it("adds the year when the data spans more than one", () => {
    expect(shortDate("2024-11-23", true)).toBe("Nov 23, 2024");
    expect(spansYears(["2024-11-23", "2025-01-04"])).toBe(true);
    expect(spansYears(["2025-11-23", "2025-01-04"])).toBe(false);
  });

  it("cuts a category that would crowd the axis", () => {
    expect(categoryTick("51e8cfdcfa77d673719845850706f2ab")).toBe(
      "51e8cfdcfa77d…"
    );
    expect(categoryTick("insight/insight")).toBe("insight/insig…");
    expect(categoryTick("chatgpt")).toBe("chatgpt");
  });

  it("prefers the date reading over the cut", () => {
    expect(categoryTick("2024-11-23 00:00:00.000")).toBe("Nov 23");
  });
});
