import { describe, expect, it } from "vitest";

import type {
  DashboardWidget,
  RunOptions,
  StatWidget,
  Widget,
} from "@/api/custom-client";

import { cellRuns, previousOptions, selectedRange } from "./board-range";

const OFFERED = ["PDC", "P30D", "P1Y"];

describe("selectedRange", () => {
  it("has no window at all for a board that offers none", () => {
    expect(selectedRange(undefined, undefined, "P30D")).toBeUndefined();
    expect(selectedRange([], "P30D", "P30D")).toBeUndefined();
  });

  it("opens on the window the URL names", () => {
    expect(selectedRange(OFFERED, "P30D", "PDC")).toBe("PDC");
  });

  it("opens on the board's default when the URL names none", () => {
    expect(selectedRange(OFFERED, "P30D", undefined)).toBe("P30D");
  });

  it("opens on the first window offered when there is no usable default", () => {
    expect(selectedRange(OFFERED, undefined, undefined)).toBe("PDC");
    expect(selectedRange(OFFERED, "PQC", undefined)).toBe("PDC");
  });

  it("does not open on a preset the board never offered", () => {
    expect(selectedRange(OFFERED, "P30D", "PQC")).toBe("P30D");
  });

  it("opens on a custom interval whether or not the board listed one", () => {
    expect(selectedRange(OFFERED, "P30D", "2026-08-01/2026-09-01")).toBe(
      "2026-08-01/2026-09-01"
    );
  });

  it("ignores a token the server would refuse", () => {
    expect(selectedRange(OFFERED, "P30D", "2026-09-02/2026-09-01")).toBe(
      "P30D"
    );
  });
});

describe("previousOptions", () => {
  const COMPARED: Widget = {
    type: "stat",
    metric: "m",
    value: "n",
    compare: {},
  };
  const PLAIN: Widget = { type: "stat", metric: "m", value: "n" };
  const LINE: Widget = { type: "line", metric: "m", x: "bucket", y: "n" };

  it.each<[string, Widget, RunOptions | undefined, RunOptions | undefined]>([
    [
      "a compared stat over a preset",
      COMPARED,
      { range: "P30D", bucket: false },
      { range: "P30D", bucket: false, previous: true },
    ],
    [
      "a compared stat over an interval",
      COMPARED,
      { range: "2026-10-01/2026-10-15", bucket: false },
      { range: "2026-10-01/2026-10-15", bucket: false, previous: true },
    ],
    ["a compared stat over all time", COMPARED, { range: "inf" }, undefined],
    ["a compared stat with no window", COMPARED, undefined, undefined],
    ["a stat that does not compare", PLAIN, { range: "P30D" }, undefined],
    ["a widget that is not a stat", LINE, { range: "P30D" }, undefined],
  ])("for %s", (_, widget, options, expected) => {
    expect(previousOptions(widget, options)).toEqual(expected);
  });
});

describe("cellRuns", () => {
  const CLOCK = { field: "day", from: "metric" } as const;
  const OVER_30_DAYS: RunOptions = { range: "P30D", bucket: false };
  const stat = (
    body: Partial<StatWidget> = {},
    clock: DashboardWidget["clock"] = CLOCK
  ): DashboardWidget => ({
    id: "w",
    name: "w",
    body: { type: "stat", metric: "m", value: "n", ...body },
    clock,
  });
  const trends = (
    clock: DashboardWidget["clock"] = CLOCK
  ): DashboardWidget => ({
    id: "w",
    name: "w",
    body: {
      type: "table",
      metric: "m",
      columns: ["team", { column: "n", show: "sparkline" }],
    },
    clock,
  });

  it.each<[string, DashboardWidget, RunOptions | undefined, unknown]>([
    [
      "a chart runs what it draws and nothing else",
      {
        id: "w",
        name: "w",
        body: { type: "line", metric: "m", x: "bucket", y: "n" },
        clock: CLOCK,
      },
      { range: "P30D", bucket: true },
      { drawn: { range: "P30D", bucket: true } },
    ],
    [
      "a compared stat with a sparkline runs the range, the previous period and the periods",
      stat({ compare: {}, sparkline: true }),
      OVER_30_DAYS,
      {
        drawn: OVER_30_DAYS,
        previous: { ...OVER_30_DAYS, previous: true },
        periods: { range: "P30D", bucket: true },
      },
    ],
    [
      "a compared stat without a sparkline runs the range and the previous period",
      stat({ compare: {} }),
      OVER_30_DAYS,
      { drawn: OVER_30_DAYS, previous: { ...OVER_30_DAYS, previous: true } },
    ],
    [
      "a stat with a sparkline on a board with no range reads its periods over all time",
      stat({ sparkline: true }),
      undefined,
      { drawn: undefined, periods: { range: "inf", bucket: true } },
    ],
    [
      "a stat with a sparkline whose metric has no clock runs what it draws",
      stat({ sparkline: true }, null),
      OVER_30_DAYS,
      { drawn: OVER_30_DAYS },
    ],
    [
      "a stat that shows its last period runs the periods alone",
      stat({ value_of: "last_period", compare: {} }),
      OVER_30_DAYS,
      { drawn: { range: "P30D", bucket: true } },
    ],
    [
      "a stat whose metric has no clock runs what it ran before",
      stat({ value_of: "last_period", compare: {} }, null),
      OVER_30_DAYS,
      { drawn: OVER_30_DAYS, previous: { ...OVER_30_DAYS, previous: true } },
    ],
    [
      "a table with a sparkline runs its rows over the range and their buckets",
      trends(),
      OVER_30_DAYS,
      { drawn: OVER_30_DAYS, periods: { range: "P30D", bucket: true } },
    ],
    [
      "a table with a sparkline on a board with no range reads its buckets over all time",
      trends(),
      undefined,
      { drawn: undefined, periods: { range: "inf", bucket: true } },
    ],
    [
      "a table with a sparkline whose metric has no clock runs what it draws",
      trends(null),
      OVER_30_DAYS,
      { drawn: OVER_30_DAYS },
    ],
    [
      "a table with a progress column runs what it draws",
      {
        id: "w",
        name: "w",
        body: {
          type: "table",
          metric: "m",
          columns: ["team", { column: "used", show: "progress", of: 10 }],
        },
        clock: CLOCK,
      },
      OVER_30_DAYS,
      { drawn: OVER_30_DAYS },
    ],
  ])("%s", (_, widget, options, expected) => {
    expect(cellRuns(widget, options)).toEqual(expected);
  });
});
