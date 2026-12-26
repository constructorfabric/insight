import type { Dashboard as FrontxDashboard } from "@gears-frontx/frontx-dashboard-root/contract";
import { describe, expect, it } from "vitest";

import type {
  DashboardRead,
  DashboardWidget,
  MetricResult,
  StatWidget,
} from "@/api/custom-client";
import { setDashboardTableSearch } from "@/lib/custom/dashboard-table-url";
import { frontxBoard } from "@/lib/custom/frontx-board";
import { bucketGrain, type Grain } from "@/lib/custom/time-range";
import {
  cellAnswer,
  lastPeriodRows,
  type CellResults,
  type PeriodRows,
} from "@/lib/custom/frontx-runs";

// WORKAROUND: the FrontX root runs transforms with this module, and the package does not export it.
import { compileTransform } from "../../../vendor/gears-frontx-templates/template-dashboard/src-app/mfe_packages/dashboard/src/runtime/cel";
// WORKAROUND: the FrontX grid checks its data with this module, and the package does not export it.
import { checkGrid } from "../../../vendor/gears-frontx-templates/template-dashboard/src-app/mfe_packages/widgets/src/grid/gridModel";

const CLOCK = { field: "day", from: "metric" } as const;

const DAY_MS = 86_400_000;

function stat(
  body: Partial<StatWidget> = {},
  {
    clock = CLOCK,
    percents = [],
  }: { clock?: DashboardWidget["clock"]; percents?: string[] } = {}
): DashboardWidget {
  return {
    id: "w",
    name: "w name",
    body: { type: "stat", metric: "m", value: "n", ...body },
    clock,
    percents,
  };
}

function read(range: string): DashboardRead {
  return {
    name: "Board",
    body: { title: "", items: [{ widget: "w" }], time_ranges: [range] },
    tags: [],
    ownerPersonId: null,
    ownerName: null,
    access: "owner",
    visibility: null,
    folders: [],
    carries: false,
  };
}

interface StatCell {
  render: Record<string, unknown>;
  data: { transform: string };
}

function cellOf(widget: DashboardWidget, range: string): StatCell {
  const board = frontxBoard("board", read(range), [widget], range);
  const [cell] = (board.file.instances[0] as unknown as FrontxDashboard).layout
    .cells;
  return cell.widget as unknown as StatCell;
}

function card(widget: DashboardWidget, range: string, results: CellResults) {
  const grain = widget.grain ?? bucketGrain(range);
  return compileTransform(cellOf(widget, range).data.transform).evaluate({
    response: cellAnswer(widget, results, grain),
  });
}

const one = (value: unknown): MetricResult => ({
  columns: ["n"],
  rows: [[value]],
});

type Day = [day: string, complete: boolean, ...values: unknown[]];

const instant = (time: number) =>
  new Date(time).toISOString().replace(".000Z", "Z");

function days(...listed: Day[]): MetricResult {
  const rows: unknown[][] = [];
  const periods = listed.map(([day, complete, ...values]) => {
    const start = Date.parse(day);
    const row = values.length > 0 ? rows.length : null;
    rows.push(...values.map((value) => [`${day} 00:00:00`, value]));
    return {
      start: instant(start),
      end: instant(start + DAY_MS),
      complete,
      row,
    };
  });

  return { columns: ["bucket", "n"], rows, periods };
}

const manyRows = ({ periods, ...result }: MetricResult): MetricResult => ({
  ...result,
  period_rows: periods?.map(({ row, ...period }) => ({
    ...period,
    rows: row === null ? [] : [row],
  })),
});

const WEEK_DAYS: Day[] = [
  ["2026-11-11", false, 4],
  ["2026-11-12", true, 10],
  ["2026-11-13", true, 12],
  ["2026-11-14", true],
  ["2026-11-15", true, null],
  ["2026-11-16", true, 8],
  ["2026-11-17", true, 16],
  ["2026-11-18", false, 3],
];

const WEEK = days(...WEEK_DAYS);

const QUIET_WEEK = days(
  ...WEEK_DAYS.map(([day, complete]): Day => [day, complete])
);

const WEEK_LINE = [10, 12, null, null, 8, 16];

const WEEK_NAMES = ["Nov 12", "Nov 13", "Nov 14", "Nov 15", "Nov 16", "Nov 17"];

describe("a stat card over its range", () => {
  const COMPARED = stat({ label: "runs", compare: {}, sparkline: true });

  it("draws the complete periods of the range oldest first, each named, with a gap for a period without a value", () => {
    expect(
      card(COMPARED, "P7D", {
        drawn: one(53),
        previous: one(40),
        periods: WEEK,
      })
    ).toEqual({
      value: 53,
      reference_value: 40,
      sparkline: WEEK_LINE,
      sparkline_labels: WEEK_NAMES,
    });
  });

  it("rounds each point of a sparkline as it rounds the headline", () => {
    expect(
      card(COMPARED, "P7D", {
        drawn: one(53.04),
        previous: one(40),
        periods: days(["2026-11-12", true, 12.34], ["2026-11-13", true, 1.234]),
      })
    ).toMatchObject({ value: 53, sparkline: [12.3, 1.23] });
  });

  it.each<[string, MetricResult, string, Grain | undefined, string[]]>([
    [
      "an hour by its day and time",
      days(
        ["2026-11-12T13:00:00Z", true, 1],
        ["2026-11-12T14:00:00Z", true, 2]
      ),
      "PDC",
      undefined,
      ["Nov 12, 13:00", "Nov 12, 14:00"],
    ],
    [
      "a week of a metric that fixes its grain by its first day",
      days(["2026-11-02", true, 1], ["2026-11-09", true, 2]),
      "P30D",
      "week",
      ["Week of Nov 2", "Week of Nov 9"],
    ],
    [
      "a day by its day and year in a range across years",
      days(["2025-12-31", true, 1], ["2026-01-01", true, 2]),
      "P30D",
      undefined,
      ["Dec 31, 2025", "Jan 1, 2026"],
    ],
    [
      "a month by its month and year",
      days(["2026-10-01", true, 1], ["2026-11-01", true, 2]),
      "P1Y",
      undefined,
      ["Oct 2026", "Nov 2026"],
    ],
  ])("names %s", (_, periods, range, grain, names) => {
    expect(
      card({ ...COMPARED, grain }, range, {
        drawn: one(53),
        previous: one(40),
        periods,
      })
    ).toMatchObject({ sparkline_labels: names });
  });

  it("keeps its caption and compares with the previous period", () => {
    expect(cellOf(COMPARED, "P7D").render).toMatchObject({
      value_label: "runs",
      reference_label: "since the previous period",
    });
  });

  it.each<[string, DashboardWidget, CellResults]>([
    [
      "its widget asks for none",
      stat({ compare: {} }),
      { drawn: one(53), previous: one(40), periods: WEEK },
    ],
    [
      "its metric has no clock",
      stat({ compare: {}, sparkline: true }, { clock: null }),
      { drawn: one(53), previous: one(40) },
    ],
    [
      "the periods run fails",
      COMPARED,
      { drawn: one(53), previous: one(40), periods: null },
    ],
    [
      "no period has rows",
      COMPARED,
      { drawn: one(53), previous: one(40), periods: QUIET_WEEK },
    ],
    [
      "no complete period has a value",
      COMPARED,
      {
        drawn: one(53),
        previous: one(40),
        periods: days(["2026-11-17", true], ["2026-11-18", false, 3]),
      },
    ],
    [
      "the periods run answers rows without their periods",
      COMPARED,
      {
        drawn: one(53),
        previous: one(40),
        periods: { ...WEEK, periods: undefined },
      },
    ],
    [
      "the periods run can answer many rows a period",
      COMPARED,
      {
        drawn: one(53),
        previous: one(40),
        periods: manyRows(WEEK),
      },
    ],
  ])("draws no sparkline when %s", (_, widget, results) => {
    expect(card(widget, "P7D", results)).toEqual({
      value: 53,
      reference_value: 40,
    });
  });
});

describe("a stat card over its last period", () => {
  const LAST = stat({
    label: "runs",
    value_of: "last_period",
    compare: {},
    sparkline: true,
  });

  it("shows the last complete period, its change from the period before, and the periods of the range", () => {
    expect(card(LAST, "P7D", { drawn: WEEK })).toEqual({
      value: 16,
      reference_value: 8,
      sparkline: WEEK_LINE,
      sparkline_labels: WEEK_NAMES,
    });
  });

  it("draws no sparkline when its widget asks for none", () => {
    expect(
      card(stat({ value_of: "last_period", compare: {} }), "P7D", {
        drawn: WEEK,
      })
    ).toEqual({ value: 16, reference_value: 8 });
  });

  it.each<[string, DashboardWidget, string, Record<string, unknown>]>([
    [
      "names the period after its caption",
      LAST,
      "P7D",
      { value_label: "runs, last full day" },
    ],
    [
      "names the period alone without a caption",
      stat({ value_of: "last_period" }),
      "P1Y",
      { value_label: "Last full month" },
    ],
    [
      "compares with the period before by its grain",
      LAST,
      "PQC",
      {
        value_label: "runs, last full week",
        reference_label: "since the week before",
      },
    ],
    [
      "reads all time by month on a board with no range",
      LAST,
      "inf",
      { reference_label: "since the month before" },
    ],
    [
      "names the grain its metric fixes over the grain of the range",
      { ...LAST, grain: "month" },
      "PQC",
      {
        value_label: "runs, last full month",
        reference_label: "since the month before",
      },
    ],
  ])("%s", (_, widget, range, render) => {
    expect(cellOf(widget, range).render).toMatchObject(render);
  });

  it.each<[string, MetricResult, number, number | null]>([
    [
      "skips the open periods at both ends of the range",
      days(
        ["2026-09-13", false, 1],
        ["2026-09-14", true, 6],
        ["2026-09-15", true, 9],
        ["2026-09-16", false, 2]
      ),
      9,
      6,
    ],
    [
      "reads the last period when every period is complete",
      days(["2026-10-01", true, 2], ["2026-10-02", true, 6]),
      6,
      2,
    ],
    [
      "shows no change when the period before has no rows",
      days(
        ["2026-10-01", true, 2],
        ["2026-10-02", true],
        ["2026-10-03", true, 4],
        ["2026-10-04", false, 1]
      ),
      4,
      null,
    ],
  ])("%s", (_, periods, value, reference) => {
    expect(card(LAST, "P7D", { drawn: periods })).toMatchObject({
      value,
      reference_value: reference,
    });
  });

  it("shows a dash beside the sparkline when the last complete period has no rows", () => {
    const quiet = days(
      ...WEEK_DAYS.map(([day, complete, ...values]): Day =>
        day === "2026-11-17" ? [day, complete] : [day, complete, ...values]
      )
    );

    expect(card(LAST, "P7D", { drawn: quiet })).toMatchObject({
      value: null,
      sparkline: [10, 12, null, null, 8, null],
    });
  });

  it("shows no change when the period before is 0, since no change from it can be computed", () => {
    const flat = days(
      ["2026-11-16", true, 0],
      ["2026-11-17", true, 16],
      ["2026-11-18", false]
    );

    expect(card(LAST, "P7D", { drawn: flat })).toMatchObject({
      value: 16,
      reference_value: null,
    });
  });

  it("shows the empty state when no period has rows", () => {
    expect(card(LAST, "P7D", { drawn: QUIET_WEEK })).toEqual({});
  });

  it("fails, rather than shows the empty state, when the run answers rows without their periods", () => {
    expect(() =>
      cellAnswer(LAST, { drawn: { ...WEEK, periods: undefined } })
    ).toThrow();
  });

  it("shows the empty state when the run answers neither rows nor periods", () => {
    expect(
      card(LAST, "P7D", { drawn: { columns: ["bucket", "n"], rows: [] } })
    ).toEqual({});
  });
});

describe("lastPeriodRows", () => {
  const WEEKS: MetricResult = {
    columns: ["bucket", "n"],
    rows: [],
    periods: [
      {
        start: "2026-09-14T00:00:00Z",
        end: "2026-09-21T00:00:00Z",
        complete: true,
        row: null,
      },
      {
        start: "2026-09-21T00:00:00Z",
        end: "2026-09-28T00:00:00Z",
        complete: true,
        row: null,
      },
      {
        start: "2026-09-28T00:00:00Z",
        end: "2026-10-05T00:00:00Z",
        complete: false,
        row: null,
      },
    ],
  };
  const HOURS: MetricResult = {
    columns: ["bucket", "n"],
    rows: [],
    periods: [
      {
        start: "2026-11-17T22:00:00Z",
        end: "2026-11-17T23:00:00Z",
        complete: true,
        row: null,
      },
    ],
  };

  const BOARD = { range: "PDC", bucket: false };

  it.each<[string, MetricResult, PeriodRows]>([
    [
      "opens the last complete day",
      WEEK,
      { options: { range: "2026-11-17/2026-11-18", bucket: false } },
    ],
    [
      "opens the last complete week",
      WEEKS,
      { options: { range: "2026-09-21/2026-09-28", bucket: false } },
    ],
    [
      "opens the whole range for an hour, which no range token can name, and says so",
      HOURS,
      {
        options: BOARD,
        note: "These rows cover all of Yesterday. The card shows only the last complete hour.",
      },
    ],
    [
      "opens the whole range without a note when no period is complete",
      { ...WEEK, periods: WEEK.periods?.filter((period) => !period.complete) },
      { options: BOARD },
    ],
    [
      "opens the whole range without a note for an answer without periods",
      one(5),
      { options: BOARD },
    ],
  ])("%s", (_, result, rows) => {
    expect(lastPeriodRows(BOARD, result)).toEqual(rows);
  });
});

describe("a ratio stat card", () => {
  const RATES = {
    ...days(
      ["2026-11-11", false],
      ["2026-11-12", true],
      ["2026-11-13", true],
      ["2026-11-14", true],
      ["2026-11-15", true],
      ["2026-11-16", true, 50],
      ["2026-11-17", true, 10],
      ["2026-11-18", false]
    ),
    columns: ["bucket", "rate"],
  };
  const ratio = (body: Partial<StatWidget>) =>
    stat(
      { value: "rate", compare: {}, sparkline: true, ...body },
      { percents: ["rate"] }
    );

  it("shows the ratio the warehouse computes over the range, not a sum or a mean of its periods, and its periods as fractions", () => {
    expect(
      card(ratio({}), "P7D", {
        drawn: { columns: ["rate"], rows: [[20]] },
        previous: { columns: ["rate"], rows: [[25]] },
        periods: RATES,
      })
    ).toEqual({
      value: 0.2,
      reference_value: 0.25,
      sparkline: [null, null, null, null, 0.5, 0.1],
      sparkline_labels: WEEK_NAMES,
    });
  });

  it("shows the ratio of the last period and of the period before it", () => {
    expect(
      card(ratio({ value_of: "last_period" }), "P7D", { drawn: RATES })
    ).toMatchObject({ value: 0.1, reference_value: 0.5 });
  });
});

describe("a table with sparkline columns", () => {
  const TRENDS: DashboardWidget = {
    id: "w",
    name: "w name",
    body: {
      type: "table",
      metric: "m",
      columns: [
        "team",
        "commits",
        { column: "commits", show: "sparkline" },
        { column: "share", show: "sparkline" },
      ],
    },
    clock: CLOCK,
    groups: ["team"],
    percents: ["share"],
  };
  const DRAWN: MetricResult = {
    columns: ["team", "commits", "share"],
    rows: [
      ["Atlas", 9, 50],
      ["Borealis", 4, 25],
      ["Cobalt", 1, 10],
    ],
  };
  const period = (day: string, complete: boolean, rows: number[]) => {
    const start = Date.parse(day);
    return {
      start: instant(start),
      end: instant(start + DAY_MS),
      complete,
      rows,
    };
  };
  const BUCKETS: MetricResult = {
    columns: ["bucket", "team", "commits", "share"],
    rows: [
      ["2026-11-14 00:00:00", "Borealis", 3, 30],
      ["2026-11-12 00:00:00", "Atlas", 4, 40],
      ["2026-11-14 00:00:00", "Atlas", 5, 60],
      ["2026-11-11 00:00:00", "Atlas", 7, 70],
      ["2026-11-12 00:00:00", "Borealis", 1, 20],
    ],
    period_rows: [
      period("2026-11-11", false, [3]),
      period("2026-11-12", true, [1, 4]),
      period("2026-11-13", true, []),
      period("2026-11-14", true, [0, 2]),
      period("2026-11-15", false, []),
    ],
  };

  const grid = (results: CellResults) => {
    const cell = cellOf(TRENDS, "P7D");
    const data = card(TRENDS, "P7D", results) as Parameters<
      typeof checkGrid
    >[1];
    expect(
      checkGrid(cell.render as unknown as Parameters<typeof checkGrid>[0], data)
    ).toBeNull();
    return data;
  };

  it("draws each row's complete buckets in order, with a gap for a bucket without a row", () => {
    expect(grid({ drawn: DRAWN, periods: BUCKETS }).rows).toEqual([
      ["Atlas", 9, [4, null, 5], [0.4, null, 0.6]],
      ["Borealis", 4, [1, null, 3], [0.2, null, 0.3]],
      ["Cobalt", 1, null, null],
    ]);
  });

  it("reads the buckets of a run that answers one row a period from its periods", () => {
    const total: DashboardWidget = { ...TRENDS, groups: [] };
    const onePeriod = (day: string, row: number | null) => {
      const { start, end, complete } = period(day, true, []);
      return { start, end, complete, row };
    };

    const answer = cellAnswer(total, {
      drawn: { columns: DRAWN.columns, rows: [DRAWN.rows[0]] },
      periods: {
        columns: ["bucket", "commits", "share"],
        rows: [
          ["2026-11-12 00:00:00", 4, 40],
          ["2026-11-14 00:00:00", 5, 60],
        ],
        periods: [
          onePeriod("2026-11-12", 0),
          onePeriod("2026-11-13", null),
          onePeriod("2026-11-14", 1),
        ],
      },
    });

    expect(answer.shownRows).toEqual([
      ["Atlas", 9, 50, [4, null, 5], [0.4, null, 0.6]],
    ]);
  });

  it("keeps each row's trend when the folded group of the metric's top goes last", () => {
    const ranked: DashboardWidget = {
      ...TRENDS,
      top: { column: "team", by: "commits", other: "Other teams" },
    };

    const answer = cellAnswer(ranked, {
      drawn: {
        columns: DRAWN.columns,
        rows: [
          ["Other teams", 2, 20],
          ["Atlas", 9, 50],
        ],
      },
      periods: {
        columns: BUCKETS.columns,
        rows: [
          ["2026-11-12 00:00:00", "Other teams", 2, 20],
          ["2026-11-12 00:00:00", "Atlas", 9, 50],
        ],
        period_rows: [period("2026-11-12", true, [0, 1])],
      },
    });

    expect(answer.shownRows).toEqual([
      ["Atlas", 9, 50, [9], [0.5]],
      ["Other teams", 2, 20, [2], [0.2]],
    ]);
  });

  it("keeps each row's value over the range when the bucket run fails", () => {
    expect(grid({ drawn: DRAWN, periods: null }).rows).toEqual([
      ["Atlas", 9, null, null],
      ["Borealis", 4, null, null],
      ["Cobalt", 1, null, null],
    ]);
  });

  it("draws no trend in any row when the bucket run reached its row limit, since any row can lack buckets", () => {
    expect(
      grid({ drawn: DRAWN, periods: { ...BUCKETS, reached_limit: true } }).rows
    ).toEqual([
      ["Atlas", 9, null, null],
      ["Borealis", 4, null, null],
      ["Cobalt", 1, null, null],
    ]);
  });

  it("keeps the last 60 complete buckets", () => {
    const first = Date.parse("2026-01-01");
    const days = Array.from({ length: 70 }, (_, index) =>
      instant(first + index * DAY_MS).slice(0, 10)
    );
    const long: MetricResult = {
      columns: BUCKETS.columns,
      rows: days.map((day, index) => [`${day} 00:00:00`, "Atlas", index, 0]),
      period_rows: days.map((day, index) => period(day, true, [index])),
    };

    const [atlas] = grid({ drawn: DRAWN, periods: long }).rows;

    expect(atlas[2]).toEqual(
      Array.from({ length: 60 }, (_, index) => index + 10)
    );
  });

  it("titles each sparkline column, gives it room to draw, and formats a percent as a fraction", () => {
    expect(cellOf(TRENDS, "P7D").render.columns).toEqual([
      { key: "c0", title: "Team" },
      { key: "c1", title: "Commits" },
      { key: "c2", title: "Commits", kind: "sparkline", width: 120 },
      {
        key: "c3",
        title: "Share",
        kind: "sparkline",
        width: 120,
        value_format: { value_type: "percent" },
      },
    ]);
  });
});

describe("a chart answer", () => {
  it("puts the folded group of the metric's top last, as the listed widget names it", () => {
    const widget: DashboardWidget = {
      id: "w",
      name: "w name",
      body: { type: "bar", metric: "m", x: "kind", y: "n", series: "repo" },
      top: { column: "repo", by: "n", other: "All other repos" },
    };
    const drawn: MetricResult = {
      columns: ["kind", "repo", "n"],
      rows: [
        ["fix", "All other repos", 4],
        ["fix", "api", 9],
      ],
    };

    expect(cellAnswer(widget, { drawn }).distinct.repo).toEqual([
      "api",
      "All other repos",
    ]);
  });

  it("keeps each dashboard table on its own URL sort and search", () => {
    const widget: DashboardWidget = {
      id: "w1",
      name: "Authors",
      body: { type: "table", metric: "m", columns: ["author"] },
    };
    setDashboardTableSearch({ "sort.w1": "-author", "q.w1": "a" });
    const answer = cellAnswer(widget, {
      drawn: { columns: ["author"], rows: [["Ada"], ["Bob"], ["Cara"]] },
    });
    setDashboardTableSearch({});
    expect(answer.shownRows).toEqual([["Cara"], ["Ada"]]);
  });
});
