import { describe, expect, it } from "vitest";

import type { PersonalMetric } from "@/api/personal-metrics-client";
import {
  calculationLabel,
  exclusiveEnd,
  isPersonalKey,
  medianRow,
  personalDefinition,
  failedPersonalKeys,
  personalKey,
  personalResults,
} from "./personal-metrics";

const metric = (over: Partial<PersonalMetric> = {}): PersonalMetric => ({
  id: "focus-hours",
  label: "Focus hours",
  unit: "h",
  format: "duration",
  direction: "lower_is_better",
  description: "Hours without meetings",
  calculation: "sum",
  shared_by: { person_id: "p1", name: "Ada", at: "2026-01-02T03:04:05.000Z" },
  ...over,
});

describe("exclusiveEnd", () => {
  it.each([
    ["a month end", { from: "2026-01-29", to: "2026-01-31" }, "2026-02-01"],
    ["a year end", { from: "2025-12-01", to: "2025-12-31" }, "2026-01-01"],
    ["the day before a leap day", { from: "2028-02-28", to: "2028-02-28" }, "2028-02-29"],
    ["a leap day", { from: "2028-02-29", to: "2028-02-29" }, "2028-03-01"],
  ])("exclusiveEnd adds one day to the end of %s", (_case, range, to) => {
    expect(exclusiveEnd(range), `case: ${_case}`).toEqual({ from: range.from, to });
  });
});

describe("personal keys", () => {
  it("personalKey prefixes the id and isPersonalKey recognises it", () => {
    expect(personalKey("abc")).toBe("personal.abc");
    expect(isPersonalKey("personal.abc")).toBe(true);
    expect(isPersonalKey("tasks_closed")).toBe(false);
  });
});

describe("personalResults", () => {
  const values = {
    values: [
      { metric: "a", person_id: "AAAA-1", value: 4 },
      { metric: "a", person_id: "BBBB-2", value: null },
      { metric: "b", person_id: "AAAA-1", value: 0 },
    ],
    teams: [],
    errors: [{ metric: "c" }, { metric: "d", detail: "no dataset named `x` is ready to be read" }],
  };

  it("personalResults keeps null values", () => {
    const out = personalResults(values, ["personal.a"]);
    expect(out.get("personal.a")?.period?.values).toEqual([
      { entity_id: "aaaa-1", value: 4 },
      { entity_id: "bbbb-2", value: null },
    ]);
  });

  it("personalResults keys by personal key and skips other metrics", () => {
    const out = personalResults(values, ["personal.a", "personal.b"]);
    expect([...out.keys()]).toEqual(["personal.a", "personal.b"]);
    expect(out.get("personal.b")?.period?.values[0]?.value).toBe(0);
  });

  it("personalResults gives a metric with no rows an empty period", () => {
    const out = personalResults(values, ["personal.c"]);
    expect(out.get("personal.c")?.period?.values).toEqual([]);
  });

  it("failedPersonalKeys names only the asked metrics insight-v3 could not read", () => {
    expect(failedPersonalKeys(values, ["personal.a", "personal.c", "personal.d"])).toEqual([
      "personal.c",
      "personal.d",
    ]);
  });
});

describe("personalDefinition", () => {
  it("personalDefinition keys a metric by its id and keeps its label, unit, direction and description", () => {
    expect(personalDefinition(metric())).toMatchObject({
      metric_key: "personal.focus-hours",
      label: "Focus hours",
      unit: "h",
      direction: "lower_is_better",
      description: "Hours without meetings",
    });
  });

  it("personalDefinition keeps the level of a percentile", () => {
    expect(
      personalDefinition(metric({ calculation: "percentile", p: 0.85 })).p
    ).toBe(0.85);
  });

  it("personalDefinition maps formats", () => {
    expect(personalDefinition(metric({ format: "number" })).format).toBe("decimal");
    expect(personalDefinition(metric({ format: "percent" })).format).toBe("percent");
    expect(personalDefinition(metric({ format: "currency" })).format).toBe("currency");
    expect(personalDefinition(metric({ format: "duration" })).format).toBe("decimal");
  });
});

describe("medianRow", () => {
  it.each([
    ["the middle row of an odd count", [5, 1, 3], 2],
    ["the lower middle row of an even count", [4, 1, 3, 2], 3],
    ["the first of equal middle values", [2, 7, 2, 1], 0],
    ["a row among rows that carry no number", [9, null, "3", 4, 1], 3],
    ["one of two numbers", [8, 6], 1],
  ])("finds the median row of %s", (_case, values, expected) => {
    expect(medianRow(values), `case: ${_case}`).toBe(expected);
  });

  it.each([
    ["no rows", []],
    ["one number", [5, null]],
    ["no numbers", ["3", null, Number.NaN]],
  ])("finds no median row when there are %s", (_case, values) => {
    expect(medianRow(values), `case: ${_case}`).toBeNull();
  });
});

describe("calculationLabel", () => {
  it.each([
    [{ calculation: "percentile", p: 0.85 }, "P85"],
    [{ calculation: "percentile", p: 0.5 }, "P50"],
    [{ calculation: "percentile", p: 0.999 }, "P99.9"],
    [{ calculation: "percentile" }, "Percentile"],
    [{ calculation: "avg", p: 0.5 }, "Average"],
    [{ calculation: "count_distinct" }, "Distinct count"],
  ] as const)("labels %o as %s", (named, label) => {
    expect(calculationLabel(named)).toBe(label);
  });
});
