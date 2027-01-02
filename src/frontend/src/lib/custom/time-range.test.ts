import { describe, expect, it } from "vitest";

import {
  RANGE_PRESETS,
  bucketGrain,
  dailyBuckets,
  isRangeToken,
  rangeLabel,
  toInterval,
  type Grain,
} from "./time-range";

describe("isRangeToken", () => {
  it("accepts every preset the server answers", () => {
    for (const preset of RANGE_PRESETS) {
      expect(isRangeToken(preset.token), preset.token).toBe(true);
    }
  });

  it("accepts an ISO interval whose end is after its start", () => {
    expect(isRangeToken("2026-08-01/2026-09-01")).toBe(true);
  });

  it.each([
    ["a duration nobody offers", "P14D"],
    ["one date alone", "2026-09-01"],
    ["an empty span", "2026-09-01/2026-09-01"],
    ["a reversed span", "2026-09-02/2026-09-01"],
    ["a day that does not exist", "2026-02-30/2026-03-01"],
    ["an unpadded date", "2026-9-1/2026-09-02"],
    ["a third date", "2026-09-01/2026-09-02/2026-09-03"],
    ["nothing at all", ""],
  ])("refuses %s", (_why, token) => {
    expect(isRangeToken(token)).toBe(false);
  });
});

describe("rangeLabel", () => {
  it("reads a preset as a person would say it", () => {
    expect(rangeLabel("P30D")).toBe("Last 30 days");
    expect(rangeLabel("inf")).toBe("All time");
    expect(rangeLabel("P1Y")).toBe("Last 365 days");
  });

  it("reads an interval as its two dates", () => {
    expect(rangeLabel("2026-08-01/2026-09-01")).toBe("2026-08-01 – 2026-09-01");
  });
});

describe("toInterval", () => {
  it("splits a valid interval into the dates it names", () => {
    expect(toInterval("2026-08-01/2026-09-01")).toEqual({
      from: "2026-08-01",
      to: "2026-09-01",
    });
  });

  it("has nothing to split out of a preset", () => {
    expect(toInterval("P30D")).toBeUndefined();
  });
});

describe("dailyBuckets", () => {
  it.each<[string | undefined, boolean]>([
    ["P7D", true],
    ["P30D", true],
    ["PMC", true],
    ["2026-10-01/2026-10-03", true],
    ["2026-10-01/2026-11-01", true],
    ["PDC", false],
    ["PQC", false],
    ["P1Y", false],
    ["inf", false],
    ["2026-10-01/2026-10-02", false],
    ["2026-10-01/2026-11-02", false],
    [undefined, false],
  ])("buckets %s by day: %s", (range, daily) => {
    expect(dailyBuckets(range)).toBe(daily);
  });

  it.each<[string | undefined, Grain, boolean]>([
    ["PQC", "day", true],
    ["PMC", "month", false],
    [undefined, "day", false],
  ])("buckets %s by the %s its metric fixes", (range, fixed, daily) => {
    expect(dailyBuckets(range, fixed)).toBe(daily);
  });
});

describe("bucketGrain", () => {
  it.each<[string, string | undefined]>([
    ["PDC", "hour"],
    ["P7D", "day"],
    ["P30D", "day"],
    ["PMC", "day"],
    ["PQC", "week"],
    ["P1Y", "month"],
    ["inf", "month"],
    ["2026-10-01/2026-10-02", "hour"],
    ["2026-10-01/2026-10-03", "day"],
    ["2026-10-01/2026-11-01", "day"],
    ["2026-10-01/2026-11-02", "week"],
    ["2026-10-01/2027-01-01", "week"],
    ["2026-10-01/2027-01-02", "month"],
    ["P14D", undefined],
  ])("buckets %s by %s, as the server does", (range, grain) => {
    expect(bucketGrain(range)).toBe(grain);
  });
});
