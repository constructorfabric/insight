import type { Dashboard as FrontxDashboard } from "@gears-frontx/frontx-dashboard-root/contract";
import { describe, expect, it } from "vitest";

import type {
  DashboardRead,
  DashboardWidget,
  MetricResult,
  RunPeriod,
  Widget,
} from "@/api/custom-client";
import { ALL_TIME, cellRuns, previousOptions } from "@/lib/custom/board-range";
import { frontxBoard } from "@/lib/custom/frontx-board";
import { cellAnswer, type CellResults } from "@/lib/custom/frontx-runs";
import { markPoint } from "@/lib/custom/mark-point";

// WORKAROUND: the FrontX root runs transforms with this module, and the package does not export it.
import { compileTransform } from "../../../vendor/gears-frontx-templates/template-dashboard/src-app/mfe_packages/dashboard/src/runtime/cel";

const CLOCK = { field: "day", from: "metric" } as const;

const RANGE = "P30D";

function listed(
  body: Widget,
  extra: Partial<DashboardWidget> = {}
): DashboardWidget {
  return { id: "w", name: "w name", body, clock: CLOCK, ...extra };
}

function read(): DashboardRead {
  return {
    name: "Board",
    body: { title: "", items: [{ widget: "w" }], time_ranges: [RANGE] },
    tags: [],
    ownerPersonId: null,
    ownerName: null,
    access: "owner",
    visibility: null,
    folders: [],
    carries: false,
  };
}

interface Cell {
  render: Record<string, unknown>;
  value_format?: unknown;
  data: { transform: string };
}

function cellOf(widget: DashboardWidget): Cell {
  const board = frontxBoard("board", read(), [widget], RANGE);
  const [cell] = (board.file.instances[0] as unknown as FrontxDashboard).layout
    .cells;
  return cell.widget as unknown as Cell;
}

function drawn(widget: DashboardWidget, results: CellResults) {
  return compileTransform(cellOf(widget).data.transform).evaluate({
    response: cellAnswer(widget, results),
  }) as { series: { name: string; points: { x: unknown; y: unknown }[] }[] };
}

const day = (date: string, row: number | null): RunPeriod => ({
  start: `${date}T00:00:00Z`,
  end: `${date}T00:00:00Z`,
  complete: true,
  row,
});

const ACTIVITY: MetricResult = {
  columns: ["bucket", "commits", "reviews"],
  rows: [
    ["2026-11-01", 4, 2],
    ["2026-11-02", 6, null],
  ],
};

const manyRows = ({ periods, ...result }: MetricResult): MetricResult => ({
  ...result,
  period_rows: periods?.map(({ row, ...period }) => ({
    ...period,
    rows: row === null ? [] : [row],
  })),
});

type ChartType = "line" | "area" | "bar";

const chartOf = (type: ChartType, plotted: Record<string, unknown>) =>
  ({ type, metric: "m", x: "bucket", ...plotted }) as Widget;

describe("a chart of several y columns", () => {
  const several = (type: ChartType) =>
    chartOf(type, { y: ["commits", "reviews"] });

  it.each(["line", "area", "bar"] as const)(
    "draws each column of a %s as one series named as the service names it, with a legend and an untitled y axis",
    (type) => {
      const widget = listed(several(type), {
        series_names: { values: ["Commits", "Reviews"] },
      });

      expect(cellOf(widget).render).toMatchObject({
        series: [
          { name: "Commits", type },
          { name: "Reviews", type },
        ],
        legend_position: "bottom",
        y_axis: { type: "value" },
      });
      expect(cellOf(widget).render.y_axis).not.toHaveProperty("label");
      expect(drawn(widget, { drawn: ACTIVITY })).toEqual({
        series: [
          {
            name: "Commits",
            points: [
              { x: "Nov 1", y: 4 },
              { x: "Nov 2", y: 6 },
            ],
          },
          {
            name: "Reviews",
            points: [
              { x: "Nov 1", y: 2 },
              { x: "Nov 2", y: null },
            ],
          },
        ],
      });
    }
  );

  it("takes the name of each series from the service, not from the name of its column", () => {
    const widget = listed(several("line"), {
      series_names: { values: ["Authored", "Reviewed"] },
    });

    expect(
      drawn(widget, { drawn: ACTIVITY }).series.map(({ name }) => name)
    ).toEqual(["Authored", "Reviewed"]);
  });

  it("writes the values of several bars, and none over several lines, which can meet at one x", () => {
    expect(cellOf(listed(several("bar"))).render).toMatchObject({
      value_labels: "always",
    });
    expect(cellOf(listed(several("line"))).render).not.toHaveProperty(
      "point_labels"
    );
    expect(cellOf(listed(several("area"))).render).not.toHaveProperty(
      "point_labels"
    );
  });

  it("formats the columns by the format they share, and leaves columns of two formats plain", () => {
    const shares = listed(several("line"), {
      percents: ["commits", "reviews"],
    });
    const mixed = listed(several("line"), { percents: ["commits"] });

    expect(cellOf(shares).value_format).toEqual({ value_type: "percent" });
    expect(drawn(shares, { drawn: ACTIVITY }).series[0].points[0].y).toBe(0.04);
    expect(cellOf(mixed).value_format).toBeUndefined();
    expect(drawn(mixed, { drawn: ACTIVITY }).series[0].points[0].y).toBe(4);
  });

  it("steps the shared y axis of several duration columns by whole durations", () => {
    const hours = listed(several("bar"), {
      units: { commits: "h", reviews: "h" },
    });

    expect(cellOf(hours).render.y_axis).toEqual({
      type: "value",
      tick_steps: "duration",
    });
  });

  it("opens the rows at the x of a picked mark, whichever series it is on", () => {
    const answer = cellAnswer(listed(several("bar")), { drawn: ACTIVITY });

    expect(markPoint(several("bar"), answer, { row: 1, series: 1 })).toEqual({
      x: "2026-11-02",
    });
  });
});

describe("a chart compared with the period before", () => {
  const compared = (type: ChartType, compare = true) =>
    chartOf(type, { y: "commits", compare });
  const NAMES = { values: ["Commits"], previous: "Previous period" };
  const shown = (
    body: Widget,
    extra: Partial<DashboardWidget> = {}
  ): DashboardWidget => listed(body, { series_names: NAMES, ...extra });

  const WITH_A_GAP: MetricResult = {
    columns: ["bucket", "commits"],
    rows: [
      ["2026-11-01", 4],
      ["2026-11-03", 8],
    ],
    periods: [
      day("2026-11-01", 0),
      day("2026-11-02", null),
      day("2026-11-03", 1),
    ],
  };
  const BEFORE: MetricResult = {
    columns: ["bucket", "commits"],
    rows: [
      ["2026-10-02", 5],
      ["2026-10-03", 6],
      ["2026-10-04", 7],
    ],
    periods: [day("2026-10-02", 0), day("2026-10-03", 1), day("2026-10-04", 2)],
  };

  it.each(["line", "area", "bar"] as const)(
    "draws the period before beside a %s as a dashed grey line with no values, named in the legend",
    (type) => {
      expect(cellOf(shown(compared(type))).render).toMatchObject({
        series: [
          { name: "Commits", type },
          {
            name: "Previous period",
            type: "line",
            line_style: "dashed",
            point_labels: "never",
          },
        ],
        series_tones: { "Previous period": "neutral" },
        legend_position: "bottom",
      });
    }
  );

  it("keeps the period before beside a bar grey when the bar's colors name it, and colours the current series", () => {
    const coloured: Widget = {
      ...compared("bar"),
      colors: { "Previous period": "#FF0000", Commits: "#2F80ED" },
    } as Widget;
    const { render } = cellOf(shown(coloured));

    expect(render.series_tones).toEqual({ "Previous period": "neutral" });
    expect(render.series_colors).toEqual({ Commits: "#2F80ED" });
  });

  it("draws each value of the period before at the x of the period of the range it lines up with", () => {
    expect(
      drawn(shown(compared("line")), { drawn: WITH_A_GAP, previous: BEFORE })
    ).toEqual({
      series: [
        {
          name: "Commits",
          points: [
            { x: "Nov 1", y: 4 },
            { x: "Nov 3", y: 8 },
          ],
        },
        {
          name: "Previous period",
          points: [
            { x: "Nov 1", y: 5 },
            { x: "Nov 3", y: 7 },
          ],
        },
      ],
    });
  });

  it("draws the period before in calendar order, as the range, when the metric answers its rows out of order", () => {
    const unordered: MetricResult = {
      ...WITH_A_GAP,
      rows: [
        ["2026-11-03", 8],
        ["2026-11-01", 4],
      ],
      periods: [
        day("2026-11-01", 1),
        day("2026-11-02", null),
        day("2026-11-03", 0),
      ],
    };

    expect(
      drawn(shown(compared("line")), { drawn: unordered, previous: BEFORE })
        .series
    ).toEqual([
      {
        name: "Commits",
        points: [
          { x: "Nov 1", y: 4 },
          { x: "Nov 3", y: 8 },
        ],
      },
      {
        name: "Previous period",
        points: [
          { x: "Nov 1", y: 5 },
          { x: "Nov 3", y: 7 },
        ],
      },
    ]);
  });

  it("leaves a gap in the period before where its period has no row, and shows its values as the range shows its own", () => {
    const sparse: MetricResult = {
      ...BEFORE,
      rows: [["2026-10-02", 50]],
      periods: [
        day("2026-10-02", 0),
        day("2026-10-03", null),
        day("2026-10-04", null),
      ],
    };
    const shares = shown(compared("line"), { percents: ["commits"] });

    expect(
      drawn(shares, { drawn: WITH_A_GAP, previous: sparse }).series[1]
    ).toEqual({
      name: "Previous period",
      points: [
        { x: "Nov 1", y: 0.5 },
        { x: "Nov 3", y: null },
      ],
    });
  });

  it("draws no point of the period before at a partial first or last week, as a quarter drawn by week has", () => {
    const WEEK_MS = 7 * 86_400_000;
    const quarter = (first: string, base: number): MetricResult => {
      const starts = Array.from(
        { length: 14 },
        (_, index) => Date.parse(first) + index * WEEK_MS
      );
      const dayOf = (time: number) => new Date(time).toISOString().slice(0, 10);
      return {
        columns: ["bucket", "commits"],
        rows: starts.map((start, index) => [dayOf(start), base + index]),
        periods: starts.map((start, index) => ({
          start: `${dayOf(start)}T00:00:00Z`,
          end: `${dayOf(start + WEEK_MS)}T00:00:00Z`,
          complete: index > 0 && index < starts.length - 1,
          row: index,
        })),
      };
    };

    const points = drawn(shown(compared("line")), {
      drawn: quarter("2026-09-28", 10),
      previous: quarter("2026-06-29", 20),
    }).series[1].points;

    expect(points.map(({ y }) => y)).toEqual([
      null,
      ...Array.from({ length: 12 }, (_, index) => 21 + index),
      null,
    ]);
  });

  it.each<[string, MetricResult, MetricResult]>([
    [
      "the last period of the range has not ended",
      {
        ...WITH_A_GAP,
        periods: [
          day("2026-11-01", 0),
          day("2026-11-02", null),
          { ...day("2026-11-03", 1), complete: false },
        ],
      },
      BEFORE,
    ],
    [
      "the last period before the range is partial",
      WITH_A_GAP,
      {
        ...BEFORE,
        periods: [
          day("2026-10-02", 0),
          day("2026-10-03", 1),
          { ...day("2026-10-04", 2), complete: false },
        ],
      },
    ],
  ])("draws no point of the period before where %s", (_, range, before) => {
    expect(
      drawn(shown(compared("line")), { drawn: range, previous: before })
        .series[1].points
    ).toEqual([
      { x: "Nov 1", y: 5 },
      { x: "Nov 3", y: null },
    ]);
  });

  it("draws the range alone when the run of the period before fails", () => {
    expect(
      drawn(shown(compared("bar")), { drawn: WITH_A_GAP, previous: null })
        .series
    ).toHaveLength(1);
  });

  it.each<[string, CellResults]>([
    [
      "the range can answer many rows a period",
      { drawn: manyRows(WITH_A_GAP), previous: BEFORE },
    ],
    [
      "the period before can answer many rows a period",
      { drawn: WITH_A_GAP, previous: manyRows(BEFORE) },
    ],
    [
      "the period before lists no periods",
      { drawn: WITH_A_GAP, previous: { ...BEFORE, periods: undefined } },
    ],
  ])("draws the range alone when %s", (_, results) => {
    expect(
      drawn(shown(compared("line")), results).series.map(({ name }) => name)
    ).toEqual(["Commits"]);
  });

  it("keeps the colour a bar widget gives its series beside the grey of the period before", () => {
    const toned = shown({
      type: "bar",
      metric: "m",
      x: "bucket",
      y: "commits",
      compare: true,
      colors: { Commits: "success" },
    });

    expect(cellOf(toned).render.series_tones).toEqual({
      Commits: "success",
      "Previous period": "neutral",
    });
  });

  it("runs the window before a bounded range, and none over all time or on the current renderer", () => {
    const widget = shown(compared("line"));
    const bounded = { range: RANGE, bucket: true };

    expect(cellRuns(widget, bounded).previous).toEqual({
      ...bounded,
      previous: true,
    });
    expect(
      cellRuns(widget, { range: ALL_TIME, bucket: true }).previous
    ).toBeUndefined();
    expect(previousOptions(widget.body, bounded)).toBeUndefined();
    expect(
      cellRuns(shown(compared("line", false)), bounded).previous
    ).toBeUndefined();
  });

  it("opens the rows of the range at the x of a picked mark", () => {
    const answer = cellAnswer(shown(compared("line")), {
      drawn: WITH_A_GAP,
      previous: BEFORE,
    });

    expect(markPoint(compared("line"), answer, { row: 1 })).toEqual({
      x: "2026-11-03",
    });
  });
});
