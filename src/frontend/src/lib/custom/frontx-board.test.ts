import type { Dashboard as FrontxDashboard } from "@gears-frontx/frontx-dashboard-root/contract";
import { describe, expect, it } from "vitest";

import type {
  DashboardItem,
  DashboardRead,
  DashboardWidget,
  DurationUnit,
  MetricResult,
  MetricTop,
  Widget,
} from "@/api/custom-client";
import { groupedNumber } from "@/components/custom/chart-format";
import { formatTableDate } from "@/lib/format";
import type { Grain } from "@/lib/custom/time-range";
import {
  frontxAnswer,
  frontxBoard,
  type FrontxAnswer,
} from "@/lib/custom/frontx-board";

// WORKAROUND: the FrontX root runs transforms with this module, and the package does not export it.
import { compileTransform } from "../../../vendor/gears-frontx-templates/template-dashboard/src-app/mfe_packages/dashboard/src/runtime/cel";
// WORKAROUND: the FrontX widgets write a number with this module, and the package does not export it.
import { formatValue } from "../../../vendor/gears-frontx-templates/template-dashboard/src-app/mfe_packages/widgets/src/format";
// WORKAROUND: the FrontX grid writes and sorts a cell with this module, and the package does not export it.
import {
  checkGrid,
  shownTextOf,
  sortRows,
} from "../../../vendor/gears-frontx-templates/template-dashboard/src-app/mfe_packages/widgets/src/grid/gridModel";

const CLOCK = { field: "day", from: "metric" } as const;

function widget(
  id: string,
  body: Widget,
  clock: DashboardWidget["clock"] = CLOCK
): DashboardWidget {
  return { id, name: `${id} name`, body, clock };
}

function read(
  items: DashboardItem[],
  timeRanges?: string[],
  title = ""
): DashboardRead {
  return {
    name: "Board name",
    body: { title, items, time_ranges: timeRanges },
    tags: [],
    ownerPersonId: null,
    ownerName: null,
    access: "owner",
    visibility: null,
    folders: [],
    carries: false,
  };
}

const WIDGETS = {
  table: widget("table", {
    type: "table",
    metric: "m",
    columns: ["bucket", "deploys"],
  }),
  line: widget("line", {
    type: "line",
    metric: "m",
    x: "bucket",
    y: "deploys",
  }),
  area: widget("area", { type: "area", metric: "m", x: "bucket", y: "open" }),
  bar: widget("bar", {
    type: "bar",
    metric: "m",
    x: "team",
    y: "deploys",
    labels: true,
  }),
  plainBar: widget("plainBar", {
    type: "bar",
    metric: "m",
    x: "team",
    y: "deploys",
  }),
  stacked: widget("stacked", {
    type: "bar",
    metric: "m",
    x: "team",
    y: "deploys",
    series: "outcome",
  }),
  stat: widget("stat", {
    type: "stat",
    metric: "m",
    value: "rate",
    label: "of deploys",
    title: "Rate",
    sparkline: true,
  }),
  count: widget("count", {
    type: "stat",
    metric: "m",
    value: "rate",
    title: "Count",
  }),
  pie: widget(
    "pie",
    { type: "pie", metric: "m", label: "state", value: "count" },
    null
  ),
  figure: widget(
    "figure",
    { type: "stat", metric: "m", value: "rate", title: "Figure" },
    null
  ),
};

const ALL = Object.values(WIDGETS);

// The served file types its instances loosely; the board puts one dashboard there.
function dashboardOf(board: ReturnType<typeof frontxBoard>): FrontxDashboard {
  return board.file.instances[0] as unknown as FrontxDashboard;
}

type GridCell = Parameters<typeof shownTextOf>[0];

const partsOf = (duration: string) =>
  [...duration.matchAll(/(-?[\d,]+) ?([a-z])/g)].map(
    ([, count, unit]) => `${count}${unit}`
  );

// FrontX types a cell's data binding as unknown; the board always sets one.
interface Bound {
  data: { request: Record<string, unknown>; transform: string };
}

function bound(cell: FrontxDashboard["layout"]["cells"][number]): Bound {
  return cell.widget as unknown as Bound;
}

function cells(items: DashboardItem[], timeRanges?: string[]) {
  return dashboardOf(frontxBoard("board", read(items, timeRanges), ALL)).layout
    .cells;
}

describe("frontxBoard", () => {
  it("draws one cell per item in order, and a note for a widget the list does not hold", () => {
    const drawn = cells([
      { heading: "Throughput" },
      { text: "Some words" },
      { widget: "table" },
      { widget: "stat" },
      { widget: "gone" },
    ]);

    expect(drawn).toHaveLength(5);
    expect(drawn[0]).toMatchObject({
      size: "large",
      frame: false,
      widget: { render: { body: "## Throughput" } },
    });
    expect(drawn[1]).toMatchObject({
      size: "large",
      frame: false,
      widget: { render: { body: "Some words" } },
    });
    expect(drawn[4]).toEqual({
      size: "medium",
      height: "low",
      widget: {
        id: expect.stringContaining(".widget.markdown_card.v1~"),
        render: {
          body: String.raw`This widget is no longer on the dashboard\.`,
          tone: "danger",
        },
      },
    });
    expect(drawn[0].widget.id).toContain(".widget.markdown_card.v1~");
    expect(drawn[2].widget.id).toContain(".widget.grid.v1~");
    expect(drawn[3].widget.id).toContain(".widget.metric_card.v1~");
  });

  it("draws a widget of a type it does not know as a note, and still draws the rest of the board", () => {
    const unknown = widget("odd", {
      type: "sankey",
      metric: "m",
    } as unknown as Widget);
    const board = frontxBoard(
      "board",
      read([{ widget: "odd" }, { widget: "line" }]),
      [unknown, WIDGETS.line]
    );
    const [note, line] = dashboardOf(board).layout.cells;

    expect(note.widget).toEqual({
      id: expect.stringContaining(".widget.markdown_card.v1~"),
      title: "odd name",
      render: { body: String.raw`Unknown widget type\.` },
    });
    expect(note).not.toHaveProperty("larger_view");
    expect(board.widgets.has(note.widget.id)).toBe(false);
    expect(line.widget.id).toContain(".widget.cartesian_chart.v1~");
  });

  it("writes a heading and a text as plain text, with their whitespace collapsed", () => {
    const [heading, text] = cells([
      { heading: "Q1 *goals* #1" },
      {
        text: "1. Ship [it](https://example.com) & <b>now</b>\n\n    `soon` _ok_!",
      },
    ]);

    expect(heading.widget.render.body).toBe(String.raw`## Q1 \*goals\* \#1`);
    expect(text.widget.render.body).toBe(
      String.raw`1\. Ship \[it\]\(https\:\/\/example\.com\) \& \<b\>now\<\/b\> \`soon\` \_ok\_\!`
    );
  });

  it("draws a heading as a section heading and a text as plain prose, both at a reading width", () => {
    const [heading, text] = cells([
      { heading: "Throughput" },
      { text: "Some words" },
    ]);

    expect(heading.widget.render).toEqual({
      body: "## Throughput",
      heading_style: "section",
      text_width: "reading",
    });
    expect(text.widget.render).toEqual({
      body: "Some words",
      text_width: "reading",
    });
  });

  it("draws no cell for a blank heading or text, which a markdown card refuses", () => {
    const drawn = cells([
      { heading: " " },
      { text: "" },
      { text: "\n" },
      { widget: "line" },
    ]);

    expect(drawn).toHaveLength(1);
    expect(drawn[0].widget.id).toContain(".widget.cartesian_chart.v1~");
  });

  it.each([
    ["table", "grid"],
    ["line", "cartesian_chart"],
    ["area", "cartesian_chart"],
    ["bar", "cartesian_chart"],
    ["stacked", "cartesian_chart"],
    ["stat", "metric_card"],
    ["pie", "pie_chart"],
  ])("draws a %s widget as a FrontX %s", (id, type) => {
    const [cell] = cells([{ widget: id }]);

    const prefix = `gts.frontx.dashboard.widget.widget.v1~frontx.dashboard.widget.data_widget.v1~frontx.dashboard.widget.${type}.v1~`;
    expect(cell.widget.id.startsWith(prefix), `widget ${id}`).toBe(true);
    expect(cell.widget.id.slice(prefix.length), `widget ${id}`).toMatch(
      /^[0-9a-f-]{36}$/
    );
  });

  it("gives each cell and larger view its own id, the same on every build", () => {
    const first = cells([{ widget: "line" }, { widget: "line" }]);
    const again = cells([{ widget: "line" }, { widget: "line" }]);
    const ids = first.flatMap((cell) => [cell.widget.id, cell.larger_view?.id]);

    expect(new Set(ids).size).toBe(4);
    expect(
      again.flatMap((cell) => [cell.widget.id, cell.larger_view?.id])
    ).toEqual(ids);
  });

  it("keeps the instance segment of a cell's ids when its chart type changes, so FrontX keeps the drawing until the new type draws", () => {
    const segment = (id: string | undefined) => id?.slice(id.lastIndexOf("~"));
    const asLine = frontxBoard("board", read([{ widget: "chart" }]), [
      widget("chart", WIDGETS.line.body),
    ]);
    const asTable = frontxBoard("board", read([{ widget: "chart" }]), [
      widget("chart", WIDGETS.table.body),
    ]);
    const [line] = dashboardOf(asLine).layout.cells;
    const [table] = dashboardOf(asTable).layout.cells;

    expect(table.widget.id).not.toBe(line.widget.id);
    expect(segment(table.widget.id)).toBe(segment(line.widget.id));
    expect(segment(table.larger_view?.id)).toBe(segment(line.larger_view?.id));
  });

  it("keeps each cell's ids when an item goes in before it", () => {
    const items: DashboardItem[] = [
      { heading: "Throughput" },
      { text: "Some words." },
      { widget: "line" },
      { widget: "stat" },
      { widget: "line" },
      { text: "Some words." },
    ];
    const idsOf = (drawn: ReturnType<typeof cells>) =>
      drawn.map((cell) => [cell.widget.id, cell.larger_view?.id ?? null]);

    const before = idsOf(cells(items));
    const after = idsOf(cells([{ text: "New first line." }, ...items]));

    expect(new Set(before.flat().filter(Boolean)).size).toBe(8);
    expect(after.slice(1)).toEqual(before);
  });

  it("maps each widget cell and larger view back to its Insight widget, and no heading, text or gone cell", () => {
    const board = frontxBoard(
      "board",
      read([
        { heading: "Throughput" },
        { text: "Some words" },
        { widget: "line" },
        { widget: "stat" },
        { widget: "gone" },
      ]),
      ALL
    );
    const [heading, text, line, stat, gone] = dashboardOf(board).layout.cells;

    expect(board.widgets.get(line.widget.id)).toBe(WIDGETS.line);
    expect(board.widgets.get(line.larger_view!.id)).toBe(WIDGETS.line);
    expect(board.widgets.get(stat.widget.id)).toBe(WIDGETS.stat);
    for (const prose of [heading, text, gone]) {
      expect(board.widgets.has(prose.widget.id), prose.widget.id).toBe(false);
    }
    expect(board.widgets.size).toBe(3);
  });

  it("sends the chosen range only for a widget with a clock on a board with time ranges", () => {
    const [line, pie] = cells(
      [{ widget: "line" }, { widget: "pie" }],
      ["P7D", "P30D"]
    );
    const [plain] = cells([{ widget: "line" }]);

    expect(bound(line).data.request).toEqual({
      method: "POST",
      path: "/api/v3/v1/dashboards/board/widgets/line/run",
      body: { bucket: true },
      variables: { range: "range" },
    });
    expect(bound(pie).data.request).toEqual({
      method: "POST",
      path: "/api/v3/v1/dashboards/board/widgets/pie/run",
    });
    expect(pie.widget.description).toBe("All time");
    expect(line.widget).not.toHaveProperty("description");
    expect(bound(plain).data.request).toEqual({
      method: "POST",
      path: "/api/v3/v1/dashboards/board/widgets/line/run",
      body: { range: "inf", bucket: true },
    });
    expect(plain.widget).not.toHaveProperty("description");
  });

  it("shows a widget's description in the line under its title, cut to what FrontX holds, and keeps All time alone in the badge of a widget without a clock", () => {
    const caveat = "Merge commits excluded";
    const described = [
      widget("line", { ...WIDGETS.line.body, description: caveat }),
      widget("pie", { ...WIDGETS.pie.body, description: caveat }, null),
      widget(
        "stat",
        { ...WIDGETS.stat.body, description: "x".repeat(161) },
        null
      ),
    ];
    const ranged = read(
      [{ widget: "line" }, { widget: "pie" }, { widget: "stat" }],
      ["P7D"]
    );
    const [line, pie, stat] = dashboardOf(
      frontxBoard("board", ranged, described)
    ).layout.cells;
    const [plain] = dashboardOf(
      frontxBoard("board", read([{ widget: "line" }]), described)
    ).layout.cells;
    const [undescribed] = cells([{ widget: "line" }]);

    expect(line.widget.subtitle).toBe(caveat);
    expect(line.larger_view?.subtitle).toBe(caveat);
    expect(line.widget).not.toHaveProperty("description");
    expect(pie.widget).toMatchObject({
      description: "All time",
      subtitle: caveat,
    });
    expect(pie.larger_view).toMatchObject({
      description: "All time",
      subtitle: caveat,
    });
    expect(stat.widget).toMatchObject({
      description: "All time",
      subtitle: `${"x".repeat(159)}…`,
    });
    expect(plain.widget.subtitle).toBe(caveat);
    expect(plain.widget).not.toHaveProperty("description");
    expect(undescribed.widget).not.toHaveProperty("subtitle");
  });

  it("gives a widget with a clock on a board with time ranges the window's empty text, and every other widget No data", () => {
    const board = frontxBoard(
      "board",
      read([{ widget: "line" }, { widget: "pie" }], ["P7D"]),
      ALL
    );
    const [clocked, timeless] = dashboardOf(board).layout.cells;
    const window = "Nothing in this window. Try a wider range.";

    expect(clocked.widget.empty_text).toBe(window);
    expect(clocked.larger_view?.empty_text).toBe(window);
    expect(timeless.widget.empty_text).toBe("No data.");
    expect(timeless.larger_view?.empty_text).toBe("No data.");
    expect(cells([{ widget: "line" }])[0].widget.empty_text).toBe("No data.");
  });

  it.each<[string, DashboardWidget, string[] | undefined, object]>([
    [
      "a line over buckets with a clock on a board with no window over all time",
      WIDGETS.line,
      undefined,
      { body: { range: "inf", bucket: true } },
    ],
    [
      "a bar over teams on a board with no window with no range",
      WIDGETS.bar,
      undefined,
      {},
    ],
    [
      "a line over buckets with no clock on a board with no window with no range",
      widget("line", WIDGETS.line.body, null),
      undefined,
      {},
    ],
    [
      "a line over buckets on a board with a window over that window",
      WIDGETS.line,
      ["P30D"],
      { body: { bucket: true }, variables: { range: "range" } },
    ],
  ])(
    "runs %s, in the cell and its larger view",
    (_, drawn, timeRanges, sent) => {
      const board = frontxBoard(
        "board",
        read([{ widget: drawn.id }], timeRanges),
        [drawn]
      );
      const [cell] = dashboardOf(board).layout.cells;

      for (const instance of [cell.widget, cell.larger_view]) {
        expect((instance as unknown as Bound).data.request).toEqual({
          method: "POST",
          path: `/api/v3/v1/dashboards/board/widgets/${drawn.id}/run`,
          ...sent,
        });
      }
    }
  );

  it("asks for buckets only when the widget draws the bucket column", () => {
    const [bar] = cells([{ widget: "bar" }], ["P7D"]);

    expect(bound(bar).data.request).toMatchObject({ body: { bucket: false } });
  });

  it("gives a stat cell a low frame with a one-line title, and every other widget a larger view with its title whole", () => {
    const [stat] = cells([{ widget: "figure" }]);
    const [line] = cells([{ widget: "line" }]);

    expect(stat).toMatchObject({ size: "medium", height: "low" });
    expect(stat.widget.title_overflow).toBe("truncate");
    expect(line.widget).not.toHaveProperty("title_overflow");
    expect(stat).not.toHaveProperty("larger_view");
    expect(line).toMatchObject({ size: "medium", height: "high" });
    expect(line.larger_view).toMatchObject({
      title: line.widget.title,
      render: line.widget.render,
    });
  });

  it.each([
    ["figure", "small", "low"],
    ["figure", "large", "low"],
    ["stat", "small", "low"],
    ["count", "small", "low"],
    ["line", "small", "high"],
    ["line", "medium", "high"],
    ["pie", "large", "high"],
  ] as const)(
    "draws a %s widget the board sizes %s as a %s cell of that size",
    (id, size, height) => {
      const [cell] = cells([{ widget: id, size }]);

      expect(cell).toMatchObject({ size, height });
    }
  );

  it("draws a widget whose stored size is not one of the three as a medium cell, as the editor shows it", () => {
    const [cell] = cells([
      { widget: "line", size: "xl" } as unknown as DashboardItem,
    ]);

    expect(cell).toMatchObject({ size: "medium" });
  });

  it("keeps a cell's ids when its widget changes size, so a resize redraws the same cell", () => {
    const [unsized] = cells([{ widget: "line" }, { widget: "line" }]);
    const [sized] = cells([
      { widget: "line", size: "large" },
      { widget: "line" },
    ]);

    expect(sized.widget.id).toBe(unsized.widget.id);
    expect(sized.larger_view?.id).toBe(unsized.larger_view?.id);
  });

  it("maps each widget cell to its place in the board's items, and no larger view, heading or text", () => {
    const board = frontxBoard(
      "board",
      read([
        { heading: "Throughput" },
        { widget: "line" },
        { text: "Some words" },
        { widget: "stat" },
        { widget: "line" },
      ]),
      ALL
    );
    const [heading, first, text, stat, second] =
      dashboardOf(board).layout.cells;

    expect(board.places.get(first.widget.id)).toBe(1);
    expect(board.places.get(stat.widget.id)).toBe(3);
    expect(board.places.get(second.widget.id)).toBe(4);
    expect(board.places.has(first.larger_view!.id)).toBe(false);
    expect(board.places.has(heading.widget.id)).toBe(false);
    expect(board.places.has(text.widget.id)).toBe(false);
  });

  it("sizes a cell of any other widget by its own widget alone, whatever stands beside it", () => {
    const items: DashboardItem[] = [
      { widget: "line" },
      { widget: "stat" },
      { widget: "pie", size: "large" },
      { widget: "figure" },
      { heading: "Next" },
      { widget: "bar", size: "small" },
      { widget: "gone" },
    ];
    const sizeOf = ({ size, height }: { size?: string; height?: string }) => ({
      size,
      height,
    });
    const drawn = cells(items).map(sizeOf);

    for (const at of [0, 2, 5, 6])
      expect(drawn[at], `item ${at}`).toEqual(sizeOf(cells([items[at]])[0]));
    expect(drawn[0]).toEqual({ size: "medium", height: "high" });
    expect(drawn[2]).toEqual({ size: "large", height: "high" });
    expect(drawn[5]).toEqual({ size: "small", height: "high" });
    expect(drawn[6]).toEqual({ size: "medium", height: "low" });
  });

  it("gives every stat card a low cell, also one that draws a sparkline", () => {
    const items: DashboardItem[] = [
      { widget: "figure" },
      { widget: "stat" },
      { widget: "line" },
      { widget: "figure" },
      { widget: "count" },
      { heading: "Next" },
      { widget: "stat" },
      { widget: "gone" },
      { widget: "figure" },
      { widget: "pie" },
    ];

    const heights = cells(items).map((cell) => cell.height);

    expect(heights).toEqual([
      "low",
      "low",
      "high",
      "low",
      "low",
      undefined,
      "low",
      "low",
      "low",
      "high",
    ]);
  });

  it("writes value labels on a bar unless it turns them off, and a legend and a stack only on a bar with a series column", () => {
    const board = frontxBoard(
      "board",
      read([
        { widget: "bar" },
        { widget: "plainBar" },
        { widget: "stacked" },
        { widget: "off" },
      ]),
      [
        ...ALL,
        widget("off", { ...WIDGETS.plainBar.body, labels: false } as Widget),
      ]
    );
    const [bar, plain, stacked, off] = dashboardOf(board).layout.cells;

    for (const labelled of [bar, plain]) {
      expect(labelled.widget.render).toMatchObject({
        value_labels: "always",
        legend_position: "none",
        max_bar_width: 24,
      });
    }
    expect(off.widget.render).toMatchObject({
      value_labels: "auto",
      legend_position: "none",
      max_bar_width: 24,
    });
    expect(stacked.widget.render).toMatchObject({
      legend_position: "bottom",
      series_default: { stack_group: "outcome" },
      max_bar_width: 24,
      value_labels: "always",
      stack_labels: "total",
    });
    expect(stacked.widget.render).not.toHaveProperty("series");
    expect(bar.widget.render).not.toHaveProperty("series_default");
    expect(plain.widget.render).not.toHaveProperty("series_default");
  });

  it.each<[string, Widget, Record<string, unknown>, string]>([
    [
      "a line",
      { type: "line", metric: "m", x: "bucket", y: "deploys" },
      { point_labels: "always" },
      "point_labels",
    ],
    [
      "an area",
      { type: "area", metric: "m", x: "bucket", y: "open" },
      { point_labels: "always" },
      "point_labels",
    ],
    [
      "a stacked area, as its totals",
      { type: "area", metric: "m", x: "bucket", y: "open", series: "team" },
      {
        point_labels: "always",
        series_default: { type: "area", stack_group: "team" },
      },
      "point_labels",
    ],
    [
      "a pie, as each slice's share in its legend",
      { type: "pie", metric: "m", label: "state", value: "count" },
      { legend_share: true },
      "legend_share",
    ],
    [
      "a matrix heatmap",
      {
        type: "heatmap",
        metric: "m",
        x: "weekday",
        y: "team",
        value: "reviews",
      },
      { show_cell_values: true },
      "show_cell_values",
    ],
  ])(
    "writes the values of %s by default, and none with labels false",
    (_name, body, labelled, field) => {
      const board = frontxBoard(
        "board",
        read([{ widget: "on" }, { widget: "off" }]),
        [
          widget("on", body),
          widget("off", { ...body, labels: false } as Widget),
        ]
      );
      const [on, off] = dashboardOf(board).layout.cells;

      expect(on.widget.render).toMatchObject(labelled);
      expect(off.widget.render).not.toHaveProperty(field);
    }
  );

  it("names all seven weekdays of a calendar heatmap, and writes its values by default and none with labels false", () => {
    const body: Widget = {
      type: "heatmap",
      metric: "m",
      x: "bucket",
      value: "commits",
    };
    const board = frontxBoard(
      "board",
      read([{ widget: "on" }, { widget: "off" }]),
      [widget("on", body), widget("off", { ...body, labels: false } as Widget)],
      "P30D"
    );
    const [on, off] = dashboardOf(board).layout.cells;

    expect(on.widget.render).toEqual({
      mode: "calendar",
      weekday_labels: "all",
      show_cell_values: true,
      empty_tile_drill_down: false,
      drill_down: "host",
    });
    expect(off.widget.render).toEqual({
      mode: "calendar",
      weekday_labels: "all",
      empty_tile_drill_down: false,
      drill_down: "host",
    });
  });

  it("writes no point labels on a line with a series column, whose lines can meet at one x", () => {
    const board = frontxBoard("board", read([{ widget: "lines" }]), [
      widget("lines", {
        type: "line",
        metric: "m",
        x: "bucket",
        y: "deploys",
        series: "team",
      }),
    ]);
    const [cell] = dashboardOf(board).layout.cells;

    expect(cell.widget.render).not.toHaveProperty("point_labels");
  });

  it("keeps the funnel values FrontX shows by default, and writes none with labels false", () => {
    const body: Widget = {
      type: "funnel",
      metric: "m",
      stages: ["opened", "merged"],
    };
    const board = frontxBoard(
      "board",
      read([{ widget: "on" }, { widget: "off" }]),
      [widget("on", body), widget("off", { ...body, labels: false } as Widget)]
    );
    const [on, off] = dashboardOf(board).layout.cells;

    expect(on.widget.render).not.toHaveProperty("value_labels");
    expect(off.widget.render).toMatchObject({ value_labels: "never" });
  });

  it("keeps a labelled duration bar at its full width, so each two-part label stays on one line, and caps a duration bar without labels", () => {
    const labelled = { ...WIDGETS.bar, units: { deploys: "h" as const } };
    const plain = {
      ...WIDGETS.plainBar,
      body: { ...WIDGETS.plainBar.body, labels: false } as Widget,
      units: { deploys: "h" as const },
    };
    const board = frontxBoard(
      "board",
      read([{ widget: "bar" }, { widget: "plainBar" }]),
      [labelled, plain]
    );
    const [withLabels, withoutLabels] = dashboardOf(board).layout.cells;

    expect(withLabels.widget.render).toMatchObject({ value_labels: "always" });
    expect(withLabels.widget.render).not.toHaveProperty("max_bar_width");
    expect(withoutLabels.widget.render).toMatchObject({
      value_labels: "auto",
      max_bar_width: 24,
    });
  });

  it("names every bar of a horizontal bar chart, which grows as tall as its bars need", () => {
    const board = frontxBoard(
      "board",
      read([{ widget: "h" }, { widget: "bar" }]),
      [
        widget("h", { ...WIDGETS.bar.body, horizontal: true } as Widget),
        WIDGETS.bar,
      ]
    );
    const [across, upright] = dashboardOf(board).layout.cells;

    expect(across.widget.render).toMatchObject({
      orientation: "horizontal",
      x_axis: { type: "category", label: "Team", tick_labels: "all" },
    });
    expect(upright.widget.render).toMatchObject({
      x_axis: { tick_labels: "every" },
    });
  });

  it("writes one total over each stack of a labelled stacked bar, as the current chart does", () => {
    const board = frontxBoard("board", read([{ widget: "s" }]), [
      widget("s", { ...WIDGETS.stacked.body, labels: true } as Widget),
    ]);
    const [cell] = dashboardOf(board).layout.cells;

    expect(cell.widget.render).toMatchObject({
      series_default: { stack_group: "outcome" },
      value_labels: "always",
      stack_labels: "total",
    });
  });

  it("sends the picked marks of a chart cell and its larger view to the host, and of no other cell", () => {
    const heatmap = widget("heatmap", {
      type: "heatmap",
      metric: "m",
      x: "bucket",
      y: "team",
      value: "deploys",
    });
    const funnel = widget("funnel", {
      type: "funnel",
      metric: "m",
      stages: ["opened", "merged"],
    });
    const items = [
      "line",
      "stacked",
      "pie",
      "heatmap",
      "table",
      "stat",
      "funnel",
    ];
    const drawn = dashboardOf(
      frontxBoard("board", read(items.map((id) => ({ widget: id }))), [
        ...ALL,
        heatmap,
        funnel,
      ])
    ).layout.cells.map((cell) =>
      [cell.widget, cell.larger_view].map(
        (instance) => instance && "drill_down" in instance.render
      )
    );

    expect(drawn).toEqual([
      [true, true],
      [true, true],
      [true, true],
      [true, true],
      [false, false],
      [false, undefined],
      [false, false],
    ]);
    const [line] = dashboardOf(
      frontxBoard("board", read([{ widget: "line" }]), ALL)
    ).layout.cells;
    expect(line.widget.render).toMatchObject({ drill_down: "host" });
  });

  it("draws every x column on a category axis, as the current chart does, and titles each axis by its column", () => {
    const [line, bar, stacked] = cells([
      { widget: "line" },
      { widget: "bar" },
      { widget: "stacked" },
    ]);

    expect(line.widget.render).toMatchObject({
      x_axis: { type: "category", label: "Date" },
      y_axis: { type: "value", label: "Deploys" },
    });
    for (const cell of [bar, stacked]) {
      expect(cell.widget.render, cell.widget.title).toMatchObject({
        x_axis: { type: "category", label: "Team" },
        y_axis: { type: "value", label: "Deploys" },
      });
    }
  });

  it("labels every x of a line, an area and a bar, keeps the labels of a time-bucket axis level, and lets FrontX turn category labels that do not fit", () => {
    const byDay: Widget = {
      type: "bar",
      metric: "m",
      x: "bucket",
      y: "deploys",
    };
    const board = frontxBoard(
      "board",
      read([
        { widget: "line" },
        { widget: "area" },
        { widget: "byDay" },
        { widget: "bar" },
        { widget: "sideways" },
      ]),
      [
        WIDGETS.line,
        WIDGETS.area,
        widget("byDay", byDay),
        WIDGETS.bar,
        widget("sideways", { ...byDay, horizontal: true } as Widget),
      ]
    );
    const [line, area, bars, teams, sideways] = dashboardOf(board).layout.cells;

    for (const cell of [line, area, bars]) {
      expect(cell.widget.render, cell.widget.title).toMatchObject({
        x_axis: { type: "category", tick_labels: "every", tick_angle: 0 },
      });
    }
    expect(teams.widget.render).toMatchObject({
      x_axis: { type: "category", tick_labels: "every", tick_angle: "auto" },
    });
    expect(sideways.widget.render).toMatchObject({
      x_axis: { tick_labels: "all", tick_angle: "auto" },
    });
  });

  it("titles the x axis of a time chart by the grain of its run, and a category axis by its column", () => {
    const titleOf = (grain: Grain | undefined, body = WIDGETS.line.body) => {
      const board = frontxBoard("board", read([{ widget: "w" }]), [
        widget("w", body),
      ]);
      const [cell] = dashboardOf(board).layout.cells;
      const answer = {
        columns: ["bucket", "team", "deploys"],
        rows: [["2026-07-06", "web", 1]],
      };
      const data = compileTransform(bound(cell).data.transform).evaluate({
        response: { ...frontxAnswer(answer, body), grain },
      }) as { x_axis_label?: string | null };
      const render = cell.widget.render as { x_axis: { label: string } };
      return [render.x_axis.label, data.x_axis_label];
    };

    expect(titleOf("hour")).toEqual(["Date", "Hour"]);
    expect(titleOf("day")).toEqual(["Date", "Day"]);
    expect(titleOf("week")).toEqual(["Date", "Week"]);
    expect(titleOf("month")).toEqual(["Date", "Month"]);
    expect(titleOf(undefined)).toEqual(["Date", undefined]);
    expect(titleOf("week", WIDGETS.bar.body)).toEqual(["Team", undefined]);
  });

  it("sizes each table column to its widest value, numbers its rows, and shows every row a table gets on one page", () => {
    const [table] = cells([{ widget: "table" }]);

    expect(table.widget.render).toEqual({
      columns: [
        { key: "c0", title: "Date" },
        { key: "c1", title: "Deploys" },
      ],
      column_widths: "content",
      page_sizes: [500],
      search: true,
      row_numbers: true,
    });
  });

  it("numbers no row of a table with row_numbers false", () => {
    const board = frontxBoard("board", read([{ widget: "plain" }]), [
      widget("plain", { ...WIDGETS.table.body, row_numbers: false } as Widget),
    ]);
    const [table] = dashboardOf(board).layout.cells;

    expect(table.widget.render).not.toHaveProperty("row_numbers");
  });

  it("draws a pie whole, with each slice's value and share in the legend beside it and no label in a slice", () => {
    const [pie] = cells([{ widget: "pie" }]);

    expect(pie.widget.render).toEqual({
      radius: ["80%"],
      legend_position: "right",
      legend_share: true,
      drill_down: "host",
    });
  });

  it("captions a stat with its label, leaves a stat without one uncaptioned, and keeps the caption under the dash of a null value", () => {
    const board = frontxBoard(
      "board",
      read([{ widget: "a" }, { widget: "b" }]),
      [
        widget("a", { type: "stat", metric: "m", value: "v", label: "runs" }),
        widget("b", { type: "stat", metric: "m", value: "v" }),
      ]
    );
    const [labelled, bare] = dashboardOf(board).layout.cells;

    expect(labelled.widget.render).toEqual({
      value_label: "runs",
      value_label_overflow: "truncate",
      null_value: "dash",
      change_position: "headline",
    });
    expect(bare.widget.render).toEqual({
      null_value: "dash",
      change_position: "headline",
    });
  });

  it("titles the board and each widget, and falls back to their names", () => {
    const board = frontxBoard(
      "board",
      read([{ widget: "stat" }, { widget: "line" }]),
      ALL
    );
    const titled = frontxBoard("board", read([], undefined, "Delivery"), ALL);
    const dashboard = dashboardOf(board);

    expect(dashboard).toMatchObject({
      id: board.dashboardId,
      title: "Board name",
      layout: {
        flexible: false,
        description_display: "badge",
        narrow_actions: "title_row",
        badge_width: "whole",
      },
    });
    expect(dashboardOf(titled).title).toBe("Delivery");
    expect(dashboard.layout.cells.map((cell) => cell.widget.title)).toEqual([
      "Rate",
      "line name",
    ]);
  });

  it("serves only the board's dashboard: the widget types come with the widget parts", () => {
    const board = frontxBoard("board", read([{ widget: "line" }]), ALL);

    expect(board.dashboardId).toMatch(
      /^gts\.frontx\.dashboard\.dashboard\.dashboard\.v1~[0-9a-f-]{36}$/
    );
    expect(board.file).toEqual({
      types: [],
      instances: [dashboardOf(board)],
    });
    expect(frontxBoard("other", read([]), ALL).dashboardId).not.toBe(
      board.dashboardId
    );
  });
});

const TABLE_OF = (result?: MetricResult): Widget => ({
  type: "table",
  metric: "m",
  columns: result?.columns ?? [],
});

describe("frontxAnswer", () => {
  it("adds each column's position and its distinct values in the order the current stacked chart uses", () => {
    const result: MetricResult = {
      columns: ["team", "outcome", "runs"],
      rows: [
        ["Cobalt", "ok", 3],
        ["Atlas", "failed", 1],
        ["Borealis", "ok", 10],
        ["Atlas", null, null],
      ],
      percents: ["runs"],
    };

    expect(frontxAnswer(result, TABLE_OF(result))).toEqual({
      ...result,
      at: { team: 0, outcome: 1, runs: 2 },
      distinct: {
        team: ["Atlas", "Borealis", "Cobalt"],
        outcome: [null, "failed", "ok"],
        runs: [null, 1, 3, 10],
      },
      seriesGrid: [],
      shownRows: result.rows,
      xOrder: [],
      yOrder: [],
    });
  });

  it("answers no rows with empty distinct values", () => {
    expect(frontxAnswer({ columns: ["a"], rows: [] }, TABLE_OF())).toEqual({
      columns: ["a"],
      rows: [],
      at: { a: 0 },
      distinct: { a: [] },
      seriesGrid: [],
      shownRows: [],
      xOrder: [],
      yOrder: [],
    });
  });
});

function drawnData(
  body: Widget,
  percents: string[],
  answer: MetricResult,
  range?: string,
  units?: DashboardWidget["units"],
  listed: Pick<DashboardWidget, "top" | "orders_by_measure"> = {}
) {
  const board = frontxBoard(
    "board",
    read([{ widget: "w" }]),
    [{ ...widget("w", body), percents, units, ...listed }],
    range
  );
  const [cell] = dashboardOf(board).layout.cells;
  const data = compileTransform(bound(cell).data.transform).evaluate({
    response: frontxAnswer(answer, body, listed),
  });

  return { format: cell.widget.value_format, data };
}

function bucketLabelsOf(grain: Grain, buckets: string[]) {
  const board = frontxBoard(
    "board",
    read([{ widget: "line" }]),
    [WIDGETS.line],
    "PQC"
  );
  const [cell] = dashboardOf(board).layout.cells;
  const answer = {
    columns: ["bucket", "deploys"],
    rows: buckets.map((bucket) => [bucket, 1]),
  };
  const data = compileTransform(bound(cell).data.transform).evaluate({
    response: { ...frontxAnswer(answer, WIDGETS.line.body), grain },
  }) as { series: { points: { x: string; x_label?: string | null }[] }[] };
  return data.series[0].points.map((point) => [point.x, point.x_label]);
}

describe("frontxBoard data", () => {
  it("names the whole bucket of a weekly or monthly point in its tooltip, and leaves a day as its tick names it", () => {
    expect(bucketLabelsOf("week", ["2026-06-29", "2026-07-06"])).toEqual([
      ["Jun 29", "Jun 29 – Jul 5"],
      ["Jul 6", "Jul 6 – 12"],
    ]);
    expect(bucketLabelsOf("week", ["2026-12-28", "2027-01-04"])).toEqual([
      ["Dec 28, 2026", "Dec 28 – Jan 3, 2027"],
      ["Jan 4, 2027", "Jan 4 – 10, 2027"],
    ]);
    expect(bucketLabelsOf("month", ["2026-06-01", "2026-07-01"])).toEqual([
      ["Jun 2026", "June 2026"],
      ["Jul 2026", "July 2026"],
    ]);
    expect(bucketLabelsOf("day", ["2026-07-06", "2026-07-07"])).toEqual([
      ["Jul 6", undefined],
      ["Jul 7", undefined],
    ]);
  });

  it("spans a first week cut by the range from the day the range starts to that week's Sunday", () => {
    expect(
      bucketLabelsOf("week", ["2026-07-08", "2026-07-13", "2026-07-20"])
    ).toEqual([
      ["Jul 8", "Jul 8 – 12"],
      ["Jul 13", "Jul 13 – 19"],
      ["Jul 20", "Jul 20 – 26"],
    ]);
  });

  it("passes a table's rows in the order of its columns", () => {
    const table: Widget = {
      type: "table",
      metric: "m",
      columns: ["team", "runs"],
    };
    const answer = {
      columns: ["runs", "team"],
      rows: [
        [4, "Atlas"],
        [null, "Borealis"],
      ],
    };

    expect(drawnData(table, [], answer)).toEqual({
      format: undefined,
      data: {
        rows: [
          ["Atlas", 4],
          ["Borealis", null],
        ],
        total_rows: 2,
      },
    });
  });

  it.each([
    [499, 499],
    [500, 500],
    [650, 500],
  ])(
    "passes a table of %i rows to the grid as its first %i rows, with the count of all its rows",
    (count, shown) => {
      const table: Widget = { type: "table", metric: "m", columns: ["n"] };
      const answer = {
        columns: ["n"],
        rows: Array.from({ length: count }, (_, index) => [index]),
      };
      const { data } = drawnData(table, [], answer) as {
        data: { rows: unknown[][]; total_rows: number };
      };

      expect(data.rows).toHaveLength(shown);
      expect(data.rows.at(-1)).toEqual([shown - 1]);
      expect(data.total_rows).toBe(count);
    }
  );

  it("draws a bar with a series column as one series per value, in the current chart's stack order and names", () => {
    const stacked: Widget = {
      type: "bar",
      metric: "m",
      x: "team",
      y: "runs",
      series: "outcome",
    };
    const answer = {
      columns: ["team", "outcome", "runs"],
      rows: [
        ["Atlas", "ok", 3],
        ["Atlas", "failed", 1],
        ["Borealis", "ok", 2],
        ["Cobalt", "failed", null],
        ["Delta", null, 5],
        ["Ember", 7, 6],
      ],
    };

    const at = (ys: (number | null)[]) =>
      ["Atlas", "Borealis", "Cobalt", "Delta", "Ember"].map((x, index) => ({
        x,
        y: ys[index],
      }));

    expect(drawnData(stacked, [], answer).data).toEqual({
      series: [
        { name: "—", points: at([null, null, null, 5, null]) },
        { name: "7", points: at([null, null, null, null, 6]) },
        { name: "failed", points: at([1, null, null, null, null]) },
        { name: "ok", points: at([3, 2, null, null, null]) },
      ],
    });
  });

  it("links a table cell whose whole text is a web address, as the current table does", () => {
    const table: Widget = { type: "table", metric: "m", columns: ["repo"] };
    const answer = {
      columns: ["repo"],
      rows: [
        ["https://git.example.com/team/app"],
        ["http://git.example.com/team/app"],
        ["see https://git.example.com/team/app"],
        ["javascript:alert(1)"],
        [7],
        [null],
      ],
    };

    expect(drawnData(table, [], answer).data).toEqual({
      rows: [
        [
          {
            text: "https://git.example.com/team/app",
            href: "https://git.example.com/team/app",
          },
        ],
        [
          {
            text: "http://git.example.com/team/app",
            href: "http://git.example.com/team/app",
          },
        ],
        ["see https://git.example.com/team/app"],
        ["javascript:alert(1)"],
        [7],
        [null],
      ],
      total_rows: 6,
    });
  });

  it("writes a table date cell as the current table does, and sorts it by its date", () => {
    const table: Widget = { type: "table", metric: "m", columns: ["day"] };
    const days = [
      "2026-10-02 00:00:00.000",
      "2026-09-15 14:30:00",
      "2026-08-01",
    ];
    const { data } = drawnData(table, [], {
      columns: ["day"],
      rows: days.map((day) => [day]),
    });
    const cells = (data as { rows: GridCell[][] }).rows.map(([cell]) => cell);
    const textOf = (cell: GridCell) =>
      shownTextOf(cell, { key: "c0" }, undefined, "en");
    const ascending = sortRows(cells, (cell) => cell, "asc", "en");

    expect(cells.map(textOf)).toEqual(days.map(formatTableDate));
    expect(ascending.map(textOf)).toEqual([
      "1 Aug 2026",
      "15 Sep 2026, 14:30",
      "2 Oct 2026",
    ]);
  });

  it("gives every series each x in row order, so the dates of a series that starts later stay in place", () => {
    const stacked: Widget = {
      type: "bar",
      metric: "m",
      x: "bucket",
      y: "runs",
      series: "outcome",
    };
    const answer = {
      columns: ["bucket", "outcome", "runs"],
      rows: [
        ["2026-11-01", "ok", 3],
        ["2026-11-02", "failed", 1],
        ["2026-11-02", "ok", 2],
        ["2026-11-03", "failed", 4],
      ],
    };

    const { series } = drawnData(stacked, [], answer).data as {
      series: { name: string; points: { x: unknown; y: unknown }[] }[];
    };
    // FrontX lists the categories of a category axis in the order the series first deliver them.
    const categories = [
      ...new Set(series.flatMap(({ points }) => points.map(({ x }) => x))),
    ];

    expect(categories).toEqual(["Nov 1", "Nov 2", "Nov 3"]);
    expect(series).toEqual([
      {
        name: "failed",
        points: [
          { x: "Nov 1", y: null },
          { x: "Nov 2", y: 1 },
          { x: "Nov 3", y: 4 },
        ],
      },
      {
        name: "ok",
        points: [
          { x: "Nov 1", y: 3 },
          { x: "Nov 2", y: 2 },
          { x: "Nov 3", y: null },
        ],
      },
    ]);
  });

  it("delivers a labelled bar's exact value and rounds only its label to one decimal, as the current chart writes it", () => {
    const answer = {
      columns: ["team", "spend"],
      rows: [
        ["Atlas", 17.377],
        ["Borealis", 1.492],
        ["Cobalt", -0.25],
        ["Delta", 2],
        ["Ember", null],
      ],
    };
    const ys = (body: Widget, percents: string[] = []) =>
      (
        drawnData(body, percents, answer).data as {
          series: { points: { y: unknown }[] }[];
        }
      ).series[0].points.map(({ y }) => y);
    const bar: Widget = {
      type: "bar",
      metric: "m",
      x: "team",
      y: "spend",
      labels: true,
    };

    const exact = [17.377, 1.492, -0.25, 2, null];
    const labelDecimals = (body: Widget, percents: string[] = []) => {
      const board = frontxBoard("board", read([{ widget: "w" }]), [
        { ...widget("w", body), percents },
      ]);
      return dashboardOf(board).layout.cells[0].widget.render.label_decimals;
    };

    expect(ys(bar)).toEqual(exact);
    expect(labelDecimals(bar)).toBe(1);
    expect(ys({ ...bar, labels: false })).toEqual(exact);
    expect(labelDecimals({ ...bar, labels: false })).toBe(1);
    expect(labelDecimals(bar, ["spend"])).toBeUndefined();
    expect(ys(bar, ["spend"])).toEqual([
      expect.closeTo(0.17377),
      expect.closeTo(0.01492),
      expect.closeTo(-0.0025),
      expect.closeTo(0.02),
      null,
    ]);
  });

  it("adds up the rows a series repeats at one x, as the current stacked chart does", () => {
    const stacked: Widget = {
      type: "bar",
      metric: "m",
      x: "team",
      y: "runs",
      series: "outcome",
    };
    const answer = {
      columns: ["team", "outcome", "runs"],
      rows: [
        ["Atlas", "ok", 3],
        ["Atlas", "ok", 2],
        ["Atlas", "failed", null],
        ["Atlas", "failed", null],
      ],
    };

    expect(drawnData(stacked, [], answer).data).toEqual({
      series: [
        { name: "failed", points: [{ x: "Atlas", y: null }] },
        { name: "ok", points: [{ x: "Atlas", y: 5 }] },
      ],
    });
  });

  it("names the one series of a line or area after its y column", () => {
    const area: Widget = { type: "area", metric: "m", x: "team", y: "open" };
    const answer = { columns: ["team", "open"], rows: [["Atlas", 2]] };

    expect(drawnData(area, [], answer).data).toEqual({
      series: [{ name: "Open", points: [{ x: "Atlas", y: 2 }] }],
    });
  });

  it("draws each row of a pie as a slice", () => {
    const pie: Widget = {
      type: "pie",
      metric: "m",
      label: "state",
      value: "n",
    };
    const answer = {
      columns: ["n", "state"],
      rows: [
        [3, "open"],
        [null, "closed"],
      ],
    };

    expect(drawnData(pie, [], answer)).toEqual({
      format: undefined,
      data: {
        slices: [
          { label: "open", value: 3 },
          { label: "closed", value: null },
        ],
      },
    });
  });

  it("names a pie slice whose label is null with a dash, as a series with no name", () => {
    const pie: Widget = {
      type: "pie",
      metric: "m",
      label: "state",
      value: "n",
    };
    const answer = {
      columns: ["state", "n"],
      rows: [
        ["open", 3],
        [null, 2],
        [2024, 1],
      ],
    };

    expect(drawnData(pie, [], answer).data).toEqual({
      slices: [
        { label: "open", value: 3 },
        { label: "—", value: 2 },
        { label: 2024, value: 1 },
      ],
    });
  });

  it("writes a true or false value as its text, as the current chart and table do, since FrontX takes text and numbers only", () => {
    const answer = {
      columns: ["automated", "n"],
      rows: [
        [true, 3],
        [false, 2],
      ],
    };
    const pie: Widget = {
      type: "pie",
      metric: "m",
      label: "automated",
      value: "n",
    };
    const bar: Widget = { type: "bar", metric: "m", x: "automated", y: "n" };
    const table: Widget = {
      type: "table",
      metric: "m",
      columns: ["automated", "n"],
    };

    expect(drawnData(pie, [], answer).data).toEqual({
      slices: [
        { label: "true", value: 3 },
        { label: "false", value: 2 },
      ],
    });
    expect(drawnData(bar, [], answer).data).toMatchObject({
      series: [{ points: [{ x: "true" }, { x: "false" }] }],
    });
    expect(drawnData(table, [], answer).data).toMatchObject({
      rows: [
        ["true", 3],
        ["false", 2],
      ],
    });
  });

  it("fails the transform when the answer lacks a column the widget names", () => {
    const line: Widget = { type: "line", metric: "m", x: "bucket", y: "runs" };

    expect(() =>
      drawnData(line, [], { columns: ["bucket"], rows: [["2026-11-03", 1]] })
    ).toThrow();
  });
});

describe("frontxBoard x values", () => {
  const LINE: Widget = { type: "line", metric: "m", x: "bucket", y: "runs" };
  const BAR = {
    type: "bar",
    metric: "m",
    x: "day",
    y: "runs",
  } satisfies Widget;
  const STACKED: Widget = { ...BAR, series: "outcome" };

  function xs(
    body: Widget,
    values: unknown[],
    grain?: FrontxAnswer["grain"]
  ): unknown[] {
    const columns = [
      body.type === "line" ? "bucket" : "day",
      "runs",
      "outcome",
    ];
    const rows = values.map((value) => [value, 1, "ok"]);
    const answer = { columns, rows, grain };
    const { data } = drawnData(body, [], answer);

    return (data as { series: { points: { x: unknown }[] }[] }).series.flatMap(
      (series) => series.points.map((point) => point.x)
    );
  }

  it.each<[string, Widget]>([
    ["line over buckets", LINE],
    ["bar", BAR],
    ["bar with a series column", STACKED],
  ])(
    "writes a date category of a %s as the current chart does",
    (kind, body) => {
      expect(
        xs(body, ["2026-11-03", "2026-11-04 00:00:00", "team", 7, null]),
        kind
      ).toEqual(["Nov 3", "Nov 4", "team", 7, null]);
      expect(xs(body, ["2026-12-31", "2027-01-01"]), kind).toEqual([
        "Dec 31, 2026",
        "Jan 1, 2027",
      ]);
    }
  );

  it.each<[string, Widget]>([
    ["line over buckets", LINE],
    ["bar", BAR],
    ["bar with a series column", STACKED],
  ])(
    "writes the month and year for monthly buckets of a %s, and keeps the day for other dates",
    (kind, body) => {
      expect(
        xs(body, ["2023-04-01", "2023-05-01 00:00:00", "team", null]),
        kind
      ).toEqual(["Apr 2023", "May 2023", "team", null]);
      expect(xs(body, ["2023-05-01", "2023-05-08"]), kind).toEqual([
        "May 1",
        "May 8",
      ]);
      expect(xs(body, ["2023-05-01"]), kind).toEqual(["May 1"]);
      expect(
        xs(body, ["2023-04-20", "2023-05-01", "2023-06-01 00:00:00"]),
        kind
      ).toEqual(["Apr 2023", "May 2023", "Jun 2023"]);
      expect(xs(body, ["2023-04-30", "2023-05-01"]), kind).toEqual([
        "Apr 30",
        "May 1",
      ]);
    }
  );

  it.each<[string, Widget]>([
    ["line over buckets", LINE],
    ["bar", BAR],
    ["bar with a series column", STACKED],
  ])("writes the hour for hourly buckets of a %s", (kind, body) => {
    expect(
      xs(
        body,
        ["2026-11-03 00:00:00", "2026-11-03 01:00:00", "2026-11-03 23:00:00"],
        "hour"
      ),
      kind
    ).toEqual(["00:00", "01:00", "23:00"]);
    expect(
      xs(body, ["2026-11-03 23:00:00", "2026-11-04 00:00:00"], "hour"),
      kind
    ).toEqual(["Nov 3 23:00", "Nov 4 00:00"]);
    expect(
      xs(body, ["2026-11-03 00:00:00", "2026-11-04 00:00:00"], "hour"),
      `${kind}: hours that all fall at midnight`
    ).toEqual(["Nov 3 00:00", "Nov 4 00:00"]);
    expect(
      xs(body, ["2025-11-03 14:00:00", "2026-11-03 14:00:00"], "hour"),
      `${kind}: one hour and day in two years`
    ).toEqual(["Nov 3, 2025 14:00", "Nov 3, 2026 14:00"]);
    expect(
      xs(body, ["2026-11-03 00:00:00", "2026-11-04 00:00:00"], "day"),
      `${kind}: daily buckets`
    ).toEqual(["Nov 3", "Nov 4"]);
  });

  it("leaves a string that only starts like a date with no real month as it is", () => {
    expect(xs(BAR, ["2026-13-01", "2026-00-10"])).toEqual([
      "2026-13-01",
      "2026-00-10",
    ]);
  });

  it("draws no points for no rows", () => {
    expect(xs(BAR, [])).toEqual([]);
    expect(xs(STACKED, [])).toEqual([]);
  });
});

describe("frontxBoard percent columns", () => {
  const STAT: Widget = { type: "stat", metric: "m", value: "rate" };
  const RATE = { columns: ["rate"], rows: [[12.8]] };

  it("shows a percent stat as a FrontX percent of the fraction", () => {
    expect(drawnData(STAT, ["rate"], RATE)).toEqual({
      format: { value_type: "percent" },
      data: { value: 0.128 },
    });
  });

  it("leaves a stat that is not a percent as the number it is", () => {
    expect(drawnData(STAT, [], RATE)).toEqual({
      format: undefined,
      data: { value: 12.8 },
    });
  });

  it("reads a widgets answer with no percents field as no percent columns", () => {
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      widget("w", STAT),
    ]);
    const [cell] = dashboardOf(board).layout.cells;

    expect(cell.widget).not.toHaveProperty("value_format");
  });

  it.each([
    47.25, 12.25, 10, 9.876, 0.5, 0, 1234, 1_234_567.25, -47.25, -3.125, 1e18,
    -1e18,
  ])("writes the stat %d as the current stat does", (value) => {
    for (const percents of [[], ["rate"]]) {
      const { format, data } = drawnData(STAT, percents, {
        columns: ["rate"],
        rows: [[value]],
      });

      expect(
        formatValue((data as { value: number }).value, format, "en"),
        `${value} with percents ${String(percents)}`
      ).toBe(groupedNumber(value, percents.length > 0 ? "%" : ""));
    }
  });

  it("draws a percent stat with no rows as empty, and a null value as no value", () => {
    expect(
      drawnData(STAT, ["rate"], { columns: ["rate"], rows: [] }).data
    ).toEqual({});
    expect(
      drawnData(STAT, ["rate"], { columns: ["rate"], rows: [[null]] }).data
    ).toEqual({ value: null });
  });

  it.each<[string, Widget, MetricResult, unknown]>([
    [
      "line",
      { type: "line", metric: "m", x: "bucket", y: "rate" },
      { columns: ["bucket", "rate"], rows: [["2026-10-01", 50]] },
      { series: [{ name: "Rate", points: [{ x: "Oct 1", y: 0.5 }] }] },
    ],
    [
      "bar",
      { type: "bar", metric: "m", x: "team", y: "rate" },
      { columns: ["team", "rate"], rows: [["Atlas", 25]] },
      { series: [{ name: "Rate", points: [{ x: "Atlas", y: 0.25 }] }] },
    ],
    [
      "bar with a series column",
      { type: "bar", metric: "m", x: "team", y: "rate", series: "outcome" },
      { columns: ["team", "outcome", "rate"], rows: [["Atlas", "ok", 25]] },
      { series: [{ name: "ok", points: [{ x: "Atlas", y: 0.25 }] }] },
    ],
    [
      "pie",
      { type: "pie", metric: "m", label: "state", value: "rate" },
      { columns: ["state", "rate"], rows: [["open", 75]] },
      { slices: [{ label: "open", value: 0.75 }] },
    ],
  ])(
    "divides a percent %s by 100 and formats it as a percent",
    (kind, body, answer, data) => {
      expect(drawnData(body, ["rate"], answer), kind).toEqual({
        format: { value_type: "percent" },
        data,
      });
    }
  );

  it("gives a percent table column a percent format and its rounded fraction, and leaves the others", () => {
    const table: Widget = {
      type: "table",
      metric: "m",
      columns: ["team", "rate", "runs"],
    };
    const answer = {
      columns: ["team", "runs", "rate"],
      rows: [
        ["Atlas", 40, 97.5],
        ["Borealis", 12, -2.25],
        ["Cobalt", 3, null],
      ],
    };
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      { ...widget("w", table), percents: ["rate"] },
    ]);
    const [cell] = dashboardOf(board).layout.cells;

    expect(cell.widget.render).toMatchObject({
      columns: [
        { key: "c0", title: "Team" },
        {
          key: "c1",
          title: "Rate",
          value_format: { value_type: "percent" },
        },
        { key: "c2", title: "Runs" },
      ],
    });
    expect(drawnData(table, ["rate"], answer)).toEqual({
      format: undefined,
      data: {
        rows: [
          ["Atlas", 0.975, 40],
          ["Borealis", -0.0225, 12],
          ["Cobalt", null, 3],
        ],
        total_rows: 3,
      },
    });
  });
});

describe("frontxBoard table number cells", () => {
  type GridColumn = Parameters<typeof shownTextOf>[1];
  type GridValue = Parameters<typeof shownTextOf>[0];
  const TABLE: Widget = { type: "table", metric: "m", columns: ["rate"] };

  it.each([
    97.5, 87.04, 87, 12.345, 10, 9.876, 1.2249, 1.2, 0.5, 0, -2.25, -0.001,
    1234.56,
  ])("writes the percent table cell %d as the current table does", (value) => {
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      { ...widget("w", TABLE), percents: ["rate"] },
    ]);
    const [cell] = dashboardOf(board).layout.cells;
    const [column] = (cell.widget.render as { columns: GridColumn[] }).columns;
    const { data } = drawnData(TABLE, ["rate"], {
      columns: ["rate"],
      rows: [[value]],
    });
    const [[shown]] = (data as { rows: GridValue[][] }).rows;

    expect(shownTextOf(shown, column, cell.widget.value_format, "en")).toBe(
      groupedNumber(value, "%")
    );
  });

  it.each([
    4321.789, 4321, 10, 9.876, 1.2249, 0.5, 0, -2.25, -3.14159, 1234567.25,
    123456789012,
  ])("writes the number table cell %d as the current table does", (value) => {
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      widget("w", TABLE),
    ]);
    const [cell] = dashboardOf(board).layout.cells;
    const [column] = (cell.widget.render as { columns: GridColumn[] }).columns;
    const { data } = drawnData(TABLE, [], {
      columns: ["rate"],
      rows: [[value]],
    });
    const [[shown]] = (data as { rows: GridValue[][] }).rows;

    expect(shownTextOf(shown, column, cell.widget.value_format, "en")).toBe(
      groupedNumber(value)
    );
  });

  it.each([12.345, 0.0149, 125.5, 16_078.517])(
    "writes the hours table cell %d h in the hours and minutes the current table shows, never in days",
    (value) => {
      const board = frontxBoard("board", read([{ widget: "w" }]), [
        { ...widget("w", TABLE), units: { rate: "h" } },
      ]);
      const [cell] = dashboardOf(board).layout.cells;
      const [column] = (cell.widget.render as { columns: GridColumn[] })
        .columns;
      const { data } = drawnData(
        TABLE,
        [],
        { columns: ["rate"], rows: [[value]] },
        undefined,
        { rate: "h" }
      );
      const [[shown]] = (data as { rows: GridValue[][] }).rows;

      expect(
        partsOf(shownTextOf(shown, column, cell.widget.value_format, "en"))
      ).toEqual(partsOf(groupedNumber(value, "h")));
    }
  );
});

describe("frontxBoard duration columns", () => {
  const LEAD: Widget = { type: "stat", metric: "m", value: "lead" };
  const MINUTES = {
    value_type: "duration",
    unit: "min",
    compound: true,
    compound_max: "h",
  } as const;

  it("shows a duration stat in two parts of its unit, as the number it is", () => {
    const { format, data } = drawnData(
      LEAD,
      [],
      { columns: ["lead"], rows: [[200]] },
      undefined,
      { lead: "min" }
    );

    expect({ format, data }).toEqual({ format: MINUTES, data: { value: 200 } });
    expect(formatValue(200, format, "en")).toBe("3h 20m");
  });

  it.each<[number, DurationUnit]>([
    [52, "h"],
    [0.0149, "h"],
    [12.345, "h"],
    [16_078.517, "h"],
    [-52.4, "h"],
    [983_640 / 3600, "h"],
    [983_640, "s"],
    [86_400, "s"],
    [3_599.6, "s"],
    [5_000.4, "min"],
    [1_440, "min"],
    [-90, "min"],
    [2.5, "d"],
    [1, "d"],
    [400.75, "d"],
  ])(
    "writes the duration stat %d %s in hours at most, never in days, as a dialog writes it",
    (value, unit) => {
      const { format, data } = drawnData(
        LEAD,
        [],
        { columns: ["lead"], rows: [[value]] },
        undefined,
        { lead: unit }
      );
      const shown = formatValue(
        (data as { value: number }).value,
        format,
        "en"
      );

      expect(shown).toBe(groupedNumber(value, unit));
      expect(shown).not.toMatch(/d/);
    }
  );

  it.each<[number, DurationUnit]>([
    [90, "s"],
    [59.6, "s"],
    [0.4, "ms"],
    [0.0004, "s"],
    [-2.5, "d"],
    [-0.0001, "s"],
    [0, "min"],
    [125.5, "min"],
    [999.9, "d"],
  ])(
    "writes the duration stat %d %s as the current stat does",
    (value, unit) => {
      const { format, data } = drawnData(
        LEAD,
        [],
        { columns: ["lead"], rows: [[value]] },
        undefined,
        { lead: unit }
      );

      expect(formatValue((data as { value: number }).value, format, "en")).toBe(
        groupedNumber(value, unit)
      );
    }
  );

  it("compares a duration stat with the exact previous value", () => {
    const body: Widget = { ...LEAD, compare: {} };
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      { ...widget("w", body), units: { lead: "h" } },
    ]);
    const [cell] = dashboardOf(board).layout.cells;
    const answer = (value: number) =>
      frontxAnswer({ columns: ["lead"], rows: [[value]] }, body);

    expect(
      compileTransform(bound(cell).data.transform).evaluate({
        response: { ...answer(0.0149), previous: answer(12.345) },
      })
    ).toEqual({ value: 0.0149, reference_value: 12.345 });
  });

  it.each<[string, Widget, MetricResult, unknown]>([
    [
      "line",
      { type: "line", metric: "m", x: "bucket", y: "wait" },
      { columns: ["bucket", "wait"], rows: [["2026-10-01", 50]] },
      { series: [{ name: "Wait", points: [{ x: "Oct 1", y: 50 }] }] },
    ],
    [
      "bar with a series column",
      { type: "bar", metric: "m", x: "team", y: "wait", series: "outcome" },
      { columns: ["team", "outcome", "wait"], rows: [["Atlas", "ok", 25]] },
      { series: [{ name: "ok", points: [{ x: "Atlas", y: 25 }] }] },
    ],
    [
      "pie",
      { type: "pie", metric: "m", label: "state", value: "wait" },
      { columns: ["state", "wait"], rows: [["open", 75]] },
      { slices: [{ label: "open", value: 75 }] },
    ],
    [
      "heatmap",
      { type: "heatmap", metric: "m", x: "team", y: "day", value: "wait" },
      { columns: ["team", "day", "wait"], rows: [["Atlas", "Mon", 5]] },
      {
        rows: [{ x: "Atlas", y: "Mon", value: 5 }],
        x_order: ["Atlas"],
        y_order: ["Mon"],
      },
    ],
    [
      "treemap",
      { type: "treemap", metric: "m", label: "repo", value: "wait" },
      { columns: ["repo", "wait"], rows: [["api", 9]] },
      { items: [{ label: "api", value: 9, group: null }] },
    ],
  ])(
    "formats a %s duration in its unit and keeps the number",
    (kind, body, answer, data) => {
      expect(
        drawnData(body, [], answer, undefined, { wait: "min" }),
        kind
      ).toEqual({ format: MINUTES, data });
    }
  );

  it("gives a duration table column its unit, and leaves the others", () => {
    const table: Widget = {
      type: "table",
      metric: "m",
      columns: ["team", "wait", "rate"],
    };
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      { ...widget("w", table), percents: ["rate"], units: { wait: "s" } },
    ]);
    const [cell] = dashboardOf(board).layout.cells;

    expect(cell.widget.render).toMatchObject({
      columns: [
        { key: "c0", title: "Team" },
        {
          key: "c1",
          title: "Wait",
          value_format: { value_type: "duration", unit: "s", compound: true },
        },
        {
          key: "c2",
          title: "Rate",
          value_format: { value_type: "percent" },
        },
      ],
    });
    expect(
      drawnData(table, ["rate"], {
        columns: ["team", "wait", "rate"],
        rows: [["Atlas", 340, 12.5]],
      }).data
    ).toEqual({ rows: [["Atlas", 340, 0.125]], total_rows: 1 });
  });

  it.each<[string, DashboardWidget["units"], unknown]>([
    ["every column in one unit", { a: "min", b: "min" }, MINUTES],
    ["columns in two units", { a: "min", b: "h" }, undefined],
    ["one column without a unit", { a: "min" }, undefined],
  ])("shows a funnel as durations only for %s", (_, units, format) => {
    const funnel: Widget = {
      type: "funnel",
      metric: "m",
      stages: ["a", "b"],
    };
    const answer = { columns: ["a", "b"], rows: [[1, 2]] };

    expect(drawnData(funnel, [], answer, undefined, units).format).toEqual(
      format
    );
  });

  it.each<[string, DashboardWidget["units"], unknown]>([
    ["a duration y", { b: "min" }, MINUTES],
    ["a duration x only", { a: "min" }, undefined],
  ])("formats a scatter by its y column, for %s", (_, units, format) => {
    const scatter: Widget = { type: "scatter", metric: "m", x: "a", y: "b" };
    const answer = { columns: ["a", "b"], rows: [[1, 2]] };

    expect(drawnData(scatter, [], answer, undefined, units).format).toEqual(
      format
    );
  });
});

describe("frontxBoard options", () => {
  function renderOf(body: Widget, percents: string[] = []) {
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      { ...widget("w", body), percents },
    ]);
    const [cell] = dashboardOf(board).layout.cells;

    return cell.widget.render;
  }

  it("gives each series value the tone or the hex colour its bar widget names, and neither without colors", () => {
    const toned: Widget = {
      type: "bar",
      metric: "m",
      x: "team",
      y: "n",
      series: "outcome",
      colors: { failed: "danger", ok: "success", queued: "#2F80ED" },
    };
    const plain: Widget = { ...toned, colors: undefined };

    expect(renderOf(toned)).toMatchObject({
      series_tones: { failed: "danger", ok: "success" },
      series_colors: { queued: "#2F80ED" },
    });
    expect(renderOf(toned).series_tones).not.toHaveProperty("queued");
    expect(renderOf(plain)).not.toHaveProperty("series_tones");
    expect(renderOf(plain)).not.toHaveProperty("series_colors");
  });

  it("names a blank series value and its colour with a dash, and leaves out a colour FrontX cannot name, so the bar still draws", () => {
    const long = "x".repeat(65);
    const toned: Widget = {
      type: "bar",
      metric: "m",
      x: "team",
      y: "n",
      series: "outcome",
      colors: { "": "neutral", ok: "success", [long]: "danger" },
    };
    const answer = {
      columns: ["team", "outcome", "n"],
      rows: [
        ["Atlas", "", 2],
        ["Atlas", "ok", 3],
      ],
    };
    const names = (
      drawnData(toned, [], answer).data as { series: { name: string }[] }
    ).series.map((series) => series.name);

    expect(renderOf(toned)).toMatchObject({
      series_tones: { "—": "neutral", ok: "success" },
    });
    expect(Object.keys(renderOf(toned).series_tones as object)).toEqual([
      "—",
      "ok",
    ]);
    expect(names).toEqual(["—", "ok"]);
  });

  const STAT: Widget = { type: "stat", metric: "m", value: "n", label: "runs" };
  const now = { columns: ["n"], rows: [[125]] };

  function compared(
    body: Widget,
    percents: string[],
    previous: FrontxAnswer | null | undefined
  ) {
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      { ...widget("w", body), percents },
    ]);
    const [cell] = dashboardOf(board).layout.cells;
    const answer = frontxAnswer(now, body);

    return compileTransform(bound(cell).data.transform).evaluate({
      response: previous === undefined ? answer : { ...answer, previous },
    });
  }

  it.each<[string, Widget, Record<string, unknown>]>([
    [
      "higher is better by default",
      { ...STAT, compare: {} },
      { better: "higher" },
    ],
    [
      "the direction it names",
      { ...STAT, compare: { better: "lower" } },
      { better: "lower" },
    ],
  ])(
    "compares a stat with the previous period in a badge with no words beside it, the period named only in its title and accessible name, %s",
    (_, body, render) => {
      expect(renderOf(body)).toEqual({
        value_label: "runs",
        value_label_overflow: "truncate",
        null_value: "dash",
        change_position: "headline",
        reference_display: "badge",
        reference_label: "since the previous period",
        ...render,
      });
    }
  );

  it("leaves a stat that does not compare without a reference", () => {
    expect(renderOf(STAT)).toEqual({
      value_label: "runs",
      value_label_overflow: "truncate",
      null_value: "dash",
      change_position: "headline",
    });
    expect(
      compared(STAT, [], frontxAnswer({ columns: ["n"], rows: [[100]] }, STAT))
    ).toEqual({
      value: 125,
    });
  });

  it.each<[string, string[], FrontxAnswer | null | undefined, unknown]>([
    [
      "the previous run's value",
      [],
      frontxAnswer({ columns: ["n"], rows: [[100]] }, STAT),
      100,
    ],
    [
      "the previous run's fraction on a percent column",
      ["n"],
      frontxAnswer({ columns: ["x", "n"], rows: [[0, 12.5]] }, STAT),
      0.125,
    ],
    ["no reference when the previous run failed", [], null, null],
    ["no reference when the host asked no previous run", [], undefined, null],
    [
      "no reference when the previous period has no rows",
      [],
      frontxAnswer({ columns: ["n"], rows: [] }, STAT),
      null,
    ],
    [
      "no reference when the previous value is 0, since no change from it can be computed",
      [],
      frontxAnswer({ columns: ["n"], rows: [[0]] }, STAT),
      null,
    ],
    [
      "no reference when the previous value rounds to 0",
      [],
      frontxAnswer({ columns: ["n"], rows: [[0.004]] }, STAT),
      null,
    ],
    [
      "a previous 0 on a percent column, since the change is in points",
      ["n"],
      frontxAnswer({ columns: ["n"], rows: [[0]] }, STAT),
      0,
    ],
  ])("gives a compared stat %s", (_, percents, previous, reference) => {
    const data = compared({ ...STAT, compare: {} }, percents, previous) as {
      reference_value: unknown;
    };

    expect(data.reference_value).toEqual(reference);
  });

  const BAR = { type: "bar", metric: "m", x: "team", y: "n" } satisfies Widget;
  const STACKED: Widget = { ...BAR, series: "outcome" };

  it.each<[string, Widget, string[], Record<string, unknown>]>([
    [
      "a horizontal bar",
      { ...BAR, horizontal: true },
      [],
      { orientation: "horizontal" },
    ],
    [
      "a bar stacked to 100%",
      { ...STACKED, stack: "percent" },
      [],
      { stack_mode: "percent" },
    ],
    [
      "a target on a bar",
      { ...BAR, target: { value: 40, label: "Goal" } },
      [],
      { reference_lines: [{ value: 40, label: "Goal" }] },
    ],
    [
      "a target on a percent bar, as a fraction",
      { ...BAR, target: { value: 15 } },
      ["n"],
      { reference_lines: [{ value: 0.15 }] },
    ],
    [
      "a target on a bar stacked to 100%, as a share",
      { ...STACKED, stack: "percent", target: { value: 15 } },
      [],
      { stack_mode: "percent", reference_lines: [{ value: 0.15 }] },
    ],
    [
      "a target on a line",
      {
        type: "line",
        metric: "m",
        x: "bucket",
        y: "n",
        target: { value: 3 },
      },
      [],
      { reference_lines: [{ value: 3 }] },
    ],
    [
      "a target on an area",
      {
        type: "area",
        metric: "m",
        x: "bucket",
        y: "n",
        target: { value: 3 },
      },
      [],
      { reference_lines: [{ value: 3 }] },
    ],
  ])("draws %s", (_, body, percents, expected) => {
    expect(renderOf(body, percents)).toMatchObject(expected);
  });

  it("draws no orientation, stack mode or line that the widget does not ask for", () => {
    for (const body of [BAR, STACKED, { ...BAR, stack: "percent" } as Widget]) {
      const render = renderOf(body);
      expect(render, JSON.stringify(body)).not.toHaveProperty("orientation");
      expect(render, JSON.stringify(body)).not.toHaveProperty("stack_mode");
      expect(render, JSON.stringify(body)).not.toHaveProperty(
        "reference_lines"
      );
    }
  });

  it("draws an area by series as areas stacked by that column, one series per value", () => {
    const body: Widget = {
      type: "area",
      metric: "m",
      x: "team",
      y: "n",
      series: "outcome",
    };
    const answer = {
      columns: ["team", "outcome", "n"],
      rows: [
        ["Atlas", "ok", 3],
        ["Atlas", "failed", 1],
      ],
    };

    expect(renderOf(body)).toEqual({
      legend_position: "bottom",
      series_default: { type: "area", stack_group: "outcome" },
      point_labels: "always",
      label_decimals: 1,
      x_axis: {
        type: "category",
        tick_labels: "every",
        tick_angle: "auto",
        label: "Team",
      },
      y_axis: { type: "value", label: "N" },
      drill_down: "host",
    });
    expect(drawnData(body, [], answer).data).toEqual({
      series: [
        { name: "failed", points: [{ x: "Atlas", y: 1 }] },
        { name: "ok", points: [{ x: "Atlas", y: 3 }] },
      ],
    });
  });

  it("draws a line by series as one unstacked line per value, with its target", () => {
    const body: Widget = {
      type: "line",
      metric: "m",
      x: "team",
      y: "n",
      series: "outcome",
      target: { value: 2 },
    };
    const answer = {
      columns: ["team", "outcome", "n"],
      rows: [
        ["Atlas", "ok", 3],
        ["Atlas", "failed", 1],
        ["Borealis", "ok", null],
      ],
    };

    expect(renderOf(body)).toEqual({
      legend_position: "bottom",
      series_default: { type: "line" },
      reference_lines: [{ value: 2 }],
      x_axis: {
        type: "category",
        tick_labels: "every",
        tick_angle: "auto",
        label: "Team",
      },
      y_axis: { type: "value", label: "N" },
      drill_down: "host",
    });
    expect(drawnData(body, [], answer).data).toEqual({
      series: [
        {
          name: "failed",
          points: [
            { x: "Atlas", y: 1 },
            { x: "Borealis", y: null },
          ],
        },
        {
          name: "ok",
          points: [
            { x: "Atlas", y: 3 },
            { x: "Borealis", y: null },
          ],
        },
      ],
    });
  });
});

describe("frontxBoard new types", () => {
  function cellOf(body: Widget, range?: string, percents: string[] = []) {
    const board = frontxBoard(
      "board",
      read([{ widget: "w" }]),
      [{ ...widget("w", body), percents }],
      range
    );
    return dashboardOf(board).layout.cells[0];
  }

  const typeOf = (cell: ReturnType<typeof cellOf>) =>
    /\.widget\.([a-z_]+)\.v1~[0-9a-f-]{36}$/.exec(cell.widget.id)?.[1];

  const MATRIX: Widget = {
    type: "heatmap",
    metric: "m",
    x: "bucket",
    y: "team",
    value: "n",
  };
  const CALENDAR: Widget = {
    type: "heatmap",
    metric: "m",
    x: "bucket",
    value: "n",
  };
  const FUNNEL: Widget = {
    type: "funnel",
    metric: "m",
    stages: ["opened", "reviewed", "merged"],
  };
  const TREEMAP: Widget = {
    type: "treemap",
    metric: "m",
    label: "repo",
    value: "n",
  };
  const SCATTER: Widget = {
    type: "scatter",
    metric: "m",
    x: "size",
    y: "hours",
  };

  it.each<[string, Widget, string | undefined, string]>([
    ["a heatmap with a y column", MATRIX, "PQC", "heatmap"],
    ["a calendar heatmap over daily buckets", CALENDAR, "P30D", "heatmap"],
    [
      "a calendar heatmap over wider buckets",
      CALENDAR,
      "PQC",
      "cartesian_chart",
    ],
    [
      "a calendar heatmap with no range",
      CALENDAR,
      undefined,
      "cartesian_chart",
    ],
    ["a funnel", FUNNEL, undefined, "funnel_chart"],
    ["a treemap", TREEMAP, undefined, "treemap_chart"],
    ["a scatter", SCATTER, undefined, "cartesian_chart"],
  ])("draws %s as a FrontX %s", (_, body, range, type) => {
    expect(typeOf(cellOf(body, range))).toBe(type);
  });

  it("draws a heatmap with a y column as a matrix of x by y, a tile with no value as no button, and its day and row still on the axes", () => {
    const answer = {
      columns: ["bucket", "team", "n"],
      rows: [
        ["2026-11-03 00:00:00", "Atlas", 4],
        ["2026-11-04", "Borealis", null],
      ],
    };

    expect(cellOf(MATRIX, "PQC").widget.render).toEqual({
      show_cell_values: true,
      x_axis_label: "Date",
      y_axis_label: "Team",
      drill_down: "host",
    });
    expect(drawnData(MATRIX, [], answer, "PQC")).toEqual({
      format: undefined,
      data: {
        rows: [{ x: "Nov 3", y: "Atlas", value: 4 }],
        x_order: ["Nov 3", "Nov 4"],
        y_order: ["Atlas", "Borealis"],
      },
    });
  });

  it("draws the days of a matrix heatmap in calendar order and its rows in the rank of the metric's top that the warehouse returns, also when its limit cut the rows", () => {
    // The warehouse ranks api over web by every merged row, and its limit kept only the first two days.
    const answer = {
      columns: ["bucket", "repo", "merged", "hours"],
      rows: [
        ["2026-11-03", "api", 1, 2],
        ["2026-11-03", "web", 9, 30],
        ["2026-11-03", "cli", 5, 3],
        ["2026-11-04", "api", 2, null],
        ["2026-11-04", "web", 8, 1],
        ["2026-11-04", "docs", 4, 5],
      ],
    };
    const heat: Widget = {
      ...MATRIX,
      y: "repo",
      value: "hours",
    } as Widget;

    const { data } = drawnData(heat, [], answer, "PQC", undefined, {
      top: { column: "repo", by: "merged" },
    });

    expect(data).toMatchObject({
      x_order: ["Nov 3", "Nov 4"],
      y_order: ["api", "web", "cli", "docs"],
    });
  });

  it("draws the folded group of a metric's top last, in a heatmap, a bar, a legend and a table", () => {
    const other = "All other repos";
    const top: MetricTop = { column: "repo", by: "merged", other };
    const ranked = {
      columns: ["repo", "kind", "merged"],
      rows: [
        ["api", "fix", 9],
        [other, "fix", 7],
        ["web", "feat", 4],
        [other, "feat", 2],
      ],
    };
    const bar: Widget = { type: "bar", metric: "m", x: "repo", y: "merged" };
    const xs = (
      drawnData(bar, [], ranked, undefined, undefined, { top }).data as {
        series: { points: { x: unknown }[] }[];
      }
    ).series[0].points.map(({ x }) => x);
    expect(xs).toEqual(["api", "web", other, other]);

    const legend = frontxAnswer(
      ranked,
      { type: "bar", metric: "m", x: "kind", y: "merged", series: "repo" },
      { top }
    ).distinct.repo;
    expect(legend).toEqual(["api", "web", other]);

    const table = frontxAnswer(ranked, TABLE_OF(ranked), { top }).shownRows;
    expect(table.map(([repo]) => repo)).toEqual(["api", "web", other, other]);

    const heat = frontxAnswer(
      {
        columns: ["bucket", "repo", "merged"],
        rows: [
          ["2026-11-03", other, 40],
          ["2026-11-03", "api", 9],
        ],
      },
      { type: "heatmap", metric: "m", x: "bucket", y: "repo", value: "merged" },
      { top }
    );
    expect(heat.yOrder).toEqual(["api", other]);
  });

  it("moves only the rows whose ranked column is the folded group, whatever another column holds", () => {
    const top: MetricTop = { column: "repo", by: "merged", other: "Other" };
    const answer = {
      columns: ["kind", "repo", "merged"],
      rows: [
        ["Other", "api", 9],
        ["fix", "Other", 7],
        ["refactor", "web", 4],
      ],
    };
    const bar: Widget = { type: "bar", metric: "m", x: "repo", y: "merged" };

    const result = frontxAnswer(answer, bar, { top });

    expect(result.rows.map(([, repo]) => repo)).toEqual([
      "api",
      "web",
      "Other",
    ]);
    expect(result.distinct.kind).toEqual(["fix", "Other", "refactor"]);
    expect(result.distinct.repo).toEqual(["api", "web", "Other"]);
  });

  it("keeps the y of a heatmap that the top does not rank in the order its rows come", () => {
    const answer = {
      columns: ["kind", "repo", "merged"],
      rows: [
        ["fix", "api", 1],
        ["feat", "web", 9],
        ["chore", "api", 5],
      ],
    };
    const heat: Widget = {
      type: "heatmap",
      metric: "m",
      x: "repo",
      y: "kind",
      value: "merged",
    };

    expect(
      frontxAnswer(answer, heat, { top: { column: "repo", by: "merged" } })
        .yOrder
    ).toEqual(["fix", "feat", "chore"]);
  });

  it("draws the dates on both axes of a heatmap in calendar order when the metric sorts its rows by a measure", () => {
    const answer = {
      columns: ["day", "week", "merged"],
      rows: [
        ["2026-11-05", "2026-11-09", 9],
        ["2026-11-03", "2026-11-02", 5],
        ["2026-11-04", "2026-11-16", 1],
      ],
    };
    const heat: Widget = {
      type: "heatmap",
      metric: "m",
      x: "day",
      y: "week",
      value: "merged",
    };

    const { xOrder, yOrder } = frontxAnswer(answer, heat, {
      orders_by_measure: true,
    });

    expect(xOrder).toEqual(["2026-11-03", "2026-11-04", "2026-11-05"]);
    expect(yOrder).toEqual(["2026-11-02", "2026-11-09", "2026-11-16"]);
  });

  it("keeps every category of a matrix heatmap on its axes, also one whose tiles all hold no value", () => {
    const heat: Widget = {
      type: "heatmap",
      metric: "m",
      x: "team",
      y: "day",
      value: "n",
    };
    const answer = {
      columns: ["team", "day", "n"],
      rows: [
        ["Atlas", "Mon", 4],
        ["Borealis", "Tue", null],
        ["Atlas", "Tue", null],
      ],
    };

    expect(drawnData(heat, [], answer).data).toEqual({
      rows: [{ x: "Atlas", y: "Mon", value: 4 }],
      x_order: ["Atlas", "Borealis"],
      y_order: ["Mon", "Tue"],
    });
  });

  it("keeps the dates of a chart in calendar order when the metric sorts its rows by value", () => {
    const stacked: Widget = {
      type: "bar",
      metric: "m",
      x: "bucket",
      y: "closed",
      series: "kind",
    };
    const answer = {
      columns: ["bucket", "kind", "closed"],
      rows: [
        ["2026-11-20", "bug", 9],
        ["2026-11-01", "bug", 7],
        ["2026-11-20", "task", 3],
        ["2026-11-02", "task", 2],
      ],
    };

    const series = (
      drawnData(stacked, [], answer, "PMC").data as {
        series: { name: string; points: { x: unknown }[] }[];
      }
    ).series;

    for (const { name, points } of series)
      expect(
        points.map(({ x }) => x),
        name
      ).toEqual(["Nov 1", "Nov 2", "Nov 20"]);
  });

  it.each([
    ["the bucket", "bucket", true, ["Nov 1", "Nov 2", "Nov 20"]],
    [
      "a date column of a metric no measure orders",
      "day",
      false,
      ["Nov 1", "Nov 2", "Nov 20"],
    ],
    [
      "a date column of a metric a measure orders",
      "day",
      true,
      ["Nov 20", "Nov 1", "Nov 2"],
    ],
  ] as const)(
    "orders the bars over %s as the dates or the rank say",
    (_, x, orders_by_measure, order) => {
      const bar: Widget = { type: "bar", metric: "m", x, y: "closed" };
      const answer = {
        columns: [x, "closed"],
        rows: [
          ["2026-11-20", 9],
          ["2026-11-01", 7],
          ["2026-11-02", 2],
        ],
      };

      const { data } = drawnData(bar, [], answer, "PMC", undefined, {
        orders_by_measure,
      });

      expect(
        (
          data as { series: { points: { x: unknown }[] }[] }
        ).series[0].points.map(({ x: shown }) => shown)
      ).toEqual(order);
    }
  );

  it("ticks a duration axis at whole steps of the duration, and leaves any other axis its FrontX ticks", () => {
    const board = frontxBoard(
      "board",
      read([{ widget: "w" }, { widget: "c" }, { widget: "s" }]),
      [
        { ...widget("w", WIDGETS.line.body), units: { deploys: "h" } },
        { ...widget("c", WIDGETS.line.body), units: {} },
        { ...widget("s", SCATTER), units: { size: "min" } },
      ]
    );
    const [hours, count, scatter] = dashboardOf(board).layout.cells;

    expect(hours.widget.render).toMatchObject({
      y_axis: { tick_steps: "duration" },
    });
    expect(count.widget.render).not.toHaveProperty("y_axis.tick_steps");
    expect(scatter.widget.render).toMatchObject({
      x_axis: { tick_steps: "duration" },
    });
    expect(scatter.widget.render).not.toHaveProperty("y_axis.tick_steps");
  });

  it("colours a duration heatmap by rank, so one slow cell does not wash out the others", () => {
    const board = frontxBoard(
      "board",
      read([{ widget: "w" }, { widget: "c" }]),
      [
        { ...widget("w", MATRIX), units: { n: "h" } },
        { ...widget("c", MATRIX), units: {} },
      ]
    );
    const [hours, count] = dashboardOf(board).layout.cells;

    expect(hours.widget.render).toMatchObject({ color_scale: "quantile" });
    expect(count.widget.render).not.toHaveProperty("color_scale");
  });

  it("writes the month and year on the x of a matrix heatmap over monthly buckets", () => {
    const answer = {
      columns: ["bucket", "team", "n"],
      rows: [
        ["2026-10-01", "Atlas", 4],
        ["2026-11-01", "Atlas", 2],
      ],
    };

    expect(drawnData(MATRIX, [], answer, "PQC").data).toEqual({
      rows: [
        { x: "Oct 2026", y: "Atlas", value: 4 },
        { x: "Nov 2026", y: "Atlas", value: 2 },
      ],
      x_order: ["Oct 2026", "Nov 2026"],
      y_order: ["Atlas"],
    });
  });

  it("draws a calendar heatmap over daily buckets with one tile per dated row, as a fraction on a percent column", () => {
    const answer = {
      columns: ["bucket", "n"],
      rows: [
        ["2026-11-03 00:00:00", 40],
        ["2026-11-04", 12.5],
        [null, 3],
        ["team", 3],
      ],
    };

    expect(cellOf(CALENDAR, "P30D").widget.render).toEqual({
      mode: "calendar",
      weekday_labels: "all",
      show_cell_values: true,
      empty_tile_drill_down: false,
      drill_down: "host",
    });
    expect(drawnData(CALENDAR, ["n"], answer, "P30D")).toEqual({
      format: { value_type: "percent" },
      data: {
        rows: [
          { x: "2026-11-03", value: 0.4 },
          { x: "2026-11-04", value: 0.125 },
        ],
      },
    });
  });

  it("keeps the days with no value at the ends of a calendar heatmap, as tiles with no button, and draws no day when none holds a value", () => {
    const answer = {
      columns: ["bucket", "n"],
      rows: [
        ["2026-11-02", null],
        ["2026-11-03", null],
        ["2026-11-10", 4],
        ["2026-11-17", null],
      ],
    };
    const empty = { columns: ["bucket", "n"], rows: [["2026-11-02", null]] };

    expect(cellOf(CALENDAR, "P30D").widget.render).toMatchObject({
      drill_down: "host",
      empty_tile_drill_down: false,
    });
    expect(drawnData(CALENDAR, [], answer, "P30D").data).toEqual({
      rows: [
        { x: "2026-11-02", value: null },
        { x: "2026-11-03", value: null },
        { x: "2026-11-10", value: 4 },
        { x: "2026-11-17", value: null },
      ],
    });
    expect(drawnData(CALENDAR, [], empty, "P30D").data).toEqual({ rows: [] });
  });

  it.each([11.9166, 1484.2667, 0.12345, -3.14159, 40])(
    "writes the heatmap value %d as the current heatmap table does",
    (value) => {
      const calendar = drawnData(
        CALENDAR,
        [],
        { columns: ["bucket", "n"], rows: [["2026-11-03", value]] },
        "P30D"
      );
      const matrix = drawnData(
        MATRIX,
        [],
        {
          columns: ["bucket", "team", "n"],
          rows: [["2026-11-03", "Atlas", value]],
        },
        "PQC"
      );
      const shown = ({ data, format }: typeof calendar) =>
        formatValue(
          (data as { rows: { value: number }[] }).rows[0].value,
          format,
          "en"
        );

      expect(shown(calendar)).toBe(groupedNumber(value));
      expect(shown(matrix)).toBe(groupedNumber(value));
    }
  );

  it("draws a calendar heatmap over wider buckets as bars over time", () => {
    const answer = {
      columns: ["bucket", "n"],
      rows: [["2026-11-02 00:00:00", 9]],
    };

    expect(cellOf(CALENDAR, "PQC").widget.render).toMatchObject({
      series: [{ name: "N", type: "bar" }],
      x_axis: { type: "category", label: "Date" },
      max_bar_width: 24,
    });
    expect(drawnData(CALENDAR, [], answer, "PQC").data).toEqual({
      series: [{ name: "N", points: [{ x: "Nov 2", y: 9 }] }],
    });
  });

  it("draws each listed column of a funnel's one row as a stage, in the listed order", () => {
    const answer = {
      columns: ["merged", "opened", "reviewed"],
      rows: [[30, 100, null]],
    };

    expect(drawnData(FUNNEL, [], answer).data).toEqual({
      stages: [
        { label: "Opened", value: 100 },
        { label: "Reviewed", value: null },
        { label: "Merged", value: 30 },
      ],
    });
    expect(
      drawnData(FUNNEL, [], { columns: answer.columns, rows: [] }).data
    ).toEqual({
      stages: [
        { label: "Opened", value: null },
        { label: "Reviewed", value: null },
        { label: "Merged", value: null },
      ],
    });
  });

  it("shows a funnel in percents only when every stage is a percent column", () => {
    const answer = {
      columns: ["opened", "reviewed", "merged"],
      rows: [[90, 50, 25]],
    };

    expect(
      drawnData(FUNNEL, ["opened", "reviewed", "merged"], answer)
    ).toMatchObject({
      format: { value_type: "percent" },
      data: { stages: [{ value: 0.9 }, { value: 0.5 }, { value: 0.25 }] },
    });
    expect(drawnData(FUNNEL, ["opened"], answer).format).toBeUndefined();
  });

  it("draws the 60 largest rows of a treemap, largest first, each named and in its group", () => {
    const rows = Array.from({ length: 70 }, (_, index) => [
      `repo-${index}`,
      index,
      index % 2 ? "web" : null,
    ]);
    const body: Widget = { ...TREEMAP, group: "area" };
    const { data } = drawnData(body, [], {
      columns: ["repo", "n", "area"],
      rows,
    }) as {
      data: { items: { label: string; value: number; group: unknown }[] };
    };

    expect(data.items).toHaveLength(60);
    expect(data.items[0]).toEqual({
      label: "repo-69",
      value: 69,
      group: "web",
    });
    expect(data.items[1]).toEqual({ label: "repo-68", value: 68, group: null });
    expect(data.items.at(-1)?.value).toBe(10);
  });

  it("leaves out a treemap row of 0 or below, which has no area and makes FrontX fail the whole treemap", () => {
    const { data } = drawnData(TREEMAP, [], {
      columns: ["repo", "n"],
      rows: [
        ["refund", -563],
        ["web", 40],
        ["idle", 0],
        ["unknown", null],
        ["api", 12],
      ],
    }) as { data: { items: { label: string; value: unknown }[] } };

    expect(data.items.map((item) => [item.label, item.value])).toEqual([
      ["web", 40],
      ["api", 12],
      ["unknown", null],
    ]);
  });

  it("draws a treemap whose rows are all 0 or below as one empty tile", () => {
    expect(
      drawnData(TREEMAP, [], {
        columns: ["repo", "n"],
        rows: [
          ["refund", -5],
          ["idle", 0],
        ],
      }).data
    ).toEqual({ items: [{ label: "—", value: null, group: null }] });
  });

  it("names a treemap tile with no name by a dash, and cuts a long name and group", () => {
    const body: Widget = { ...TREEMAP, group: "area" };
    const { data } = drawnData(body, [], {
      columns: ["repo", "n", "area"],
      rows: [
        [null, 3, ""],
        ["", 2, "g".repeat(41)],
        ["r".repeat(81), 1, "web"],
      ],
    }) as { data: { items: { label: string; group: unknown }[] } };

    expect(data.items.map((item) => [item.label, item.group])).toEqual([
      ["—", null],
      ["—", `${"g".repeat(39)}…`],
      [`${"r".repeat(79)}…`, "web"],
    ]);
  });

  it("draws a treemap with no rows as one empty tile, which FrontX shows as empty", () => {
    expect(
      drawnData(TREEMAP, [], { columns: ["repo", "n"], rows: [] }).data
    ).toEqual({ items: [{ label: "—", value: null, group: null }] });
  });

  it("draws a scatter on value axes titled by their columns, with a named point for each row that has both coordinates", () => {
    const body: Widget = { ...SCATTER, size: "comments", label: "pr" };
    const answer = {
      columns: ["pr", "size", "hours", "comments"],
      rows: [
        ["pr-1", 120, 5.5, 3],
        [7, "40", 2, -1],
        ["pr-3", null, 1, 2],
        [null, 10, 1, null],
      ],
    };

    expect(cellOf(body).widget.render).toEqual({
      series: [{ name: "Hours", type: "scatter" }],
      x_axis: {
        type: "value",
        label: "Size",
        value_format: { value_type: "number" },
      },
      y_axis: { type: "value", label: "Hours" },
      legend_position: "none",
      size_label: "Comments",
      drill_down: "host",
    });
    expect(drawnData(body, [], answer).data).toEqual({
      series: [
        {
          name: "Hours",
          points: [
            { x: 120, y: 5.5, size: 3, label: "pr-1" },
            { x: 40, y: 2, size: 0, label: "7" },
            { x: 10, y: 1, size: null, label: "—" },
          ],
        },
      ],
    });
  });

  it("draws a scatter's percent x and y as fractions, and formats each axis by its column", () => {
    const answer = { columns: ["size", "hours"], rows: [[40, 12.5]] };

    expect(drawnData(SCATTER, ["size", "hours"], answer)).toEqual({
      format: { value_type: "percent" },
      data: { series: [{ name: "Hours", points: [{ x: 0.4, y: 0.125 }] }] },
    });
    expect(cellOf(SCATTER, undefined, ["size"]).widget.render).toMatchObject({
      x_axis: { value_format: { value_type: "percent" } },
    });
    expect(drawnData(SCATTER, ["hours"], answer)).toEqual({
      format: { value_type: "percent" },
      data: { series: [{ name: "Hours", points: [{ x: 40, y: 0.125 }] }] },
    });
    expect(cellOf(SCATTER, undefined, ["hours"]).widget.render).toMatchObject({
      x_axis: {
        type: "value",
        label: "Size",
        value_format: { value_type: "number" },
      },
    });
  });

  it("formats a duration scatter x in two parts of its unit", () => {
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      { ...widget("w", SCATTER), units: { size: "h" } },
    ]);
    const [cell] = dashboardOf(board).layout.cells;

    expect(cell.widget.render).toMatchObject({
      x_axis: {
        value_format: { value_type: "duration", unit: "h", compound: true },
      },
    });
  });

  it("draws a scatter by series as one scatter series per value that has a point, in the current chart's order", () => {
    const body: Widget = { ...SCATTER, series: "team" };
    const answer = {
      columns: ["size", "hours", "team"],
      rows: [
        [120, 5.5, "web"],
        [40, 2, "api"],
        [10, 1, null],
        [30, null, "docs"],
        [20, 3, "api"],
      ],
    };

    expect(cellOf(body).widget.render).toEqual({
      series_default: { type: "scatter" },
      x_axis: {
        type: "value",
        label: "Size",
        value_format: { value_type: "number" },
      },
      y_axis: { type: "value", label: "Hours" },
      legend_position: "bottom",
      drill_down: "host",
    });
    expect(drawnData(body, [], answer).data).toEqual({
      series: [
        { name: "—", points: [{ x: 10, y: 1 }] },
        {
          name: "api",
          points: [
            { x: 40, y: 2 },
            { x: 20, y: 3 },
          ],
        },
        { name: "web", points: [{ x: 120, y: 5.5 }] },
      ],
    });
  });
});

describe("frontxBoard column names", () => {
  const LABELS = { code_sessions: "Code sessions", spend: "Spend (USD)" };

  function labelledCell(body: Widget, range?: string) {
    const board = frontxBoard(
      "board",
      read([{ widget: "w" }], range ? [range] : undefined),
      [{ ...widget("w", body), labels: LABELS }],
      range
    );
    return dashboardOf(board).layout.cells[0];
  }

  const renderOf = (body: Widget, range?: string) =>
    labelledCell(body, range).widget.render as Record<string, unknown>;

  const dataOf = (body: Widget, answer: MetricResult, range?: string) =>
    compileTransform(bound(labelledCell(body, range)).data.transform).evaluate({
      response: frontxAnswer(answer, body),
    });

  it("titles a table column by its label, else by its as_name, and the bucket as a date", () => {
    const table: Widget = {
      type: "table",
      metric: "m",
      columns: ["bucket", "code_sessions", "review_wait__p95"],
    };

    expect(renderOf(table, "PQC").columns).toEqual([
      { key: "c0", title: "Date" },
      { key: "c1", title: "Code sessions" },
      { key: "c2", title: "Review wait p95" },
    ]);
  });

  it("keeps the board file across a range switch that changes the bucket grain, so FrontX does not reload the board", () => {
    const bodies: Widget[] = [
      { type: "table", metric: "m", columns: ["bucket", "code_sessions"] },
      { type: "line", metric: "m", x: "bucket", y: "code_sessions" },
      {
        type: "heatmap",
        metric: "m",
        x: "team_name",
        y: "bucket",
        value: "code_sessions",
      },
      {
        type: "stat",
        metric: "m",
        value: "code_sessions",
        compare: { better: "higher" },
      },
    ];
    const ranges = ["PDC", "P30D", "PQC", "P1Y"];
    const items = bodies.map((_, index) => ({ widget: `w${index}` }));
    const widgets = bodies.map((body, index) => widget(`w${index}`, body));
    const instancesOver = (range: string | undefined) =>
      JSON.stringify(
        frontxBoard("board", read(items, ranges), widgets, range).file.instances
      );

    for (const range of [...ranges, undefined]) {
      expect(instancesOver(range), `${range}`).toBe(instancesOver("P30D"));
    }
  });

  it("names the axes and the one series of a chart by their labels, in the render and the data alike", () => {
    const line: Widget = {
      type: "line",
      metric: "m",
      x: "bucket",
      y: "code_sessions",
    };
    const answer = {
      columns: ["bucket", "code_sessions"],
      rows: [["2026-10-01", 4]],
    };

    expect(renderOf(line, "P30D")).toMatchObject({
      x_axis: { label: "Date" },
      y_axis: { label: "Code sessions" },
      series: [{ name: "Code sessions", type: "line" }],
    });
    expect(dataOf(line, answer, "P30D")).toEqual({
      series: [{ name: "Code sessions", points: [{ x: "Oct 1", y: 4 }] }],
    });
  });

  it("keeps the values of a series column as the names of its series", () => {
    const bar: Widget = {
      type: "bar",
      metric: "m",
      x: "team_name",
      y: "spend",
      series: "code_sessions",
    };
    const answer = {
      columns: ["team_name", "code_sessions", "spend"],
      rows: [["Atlas", "cli_runs", 3]],
    };

    expect(renderOf(bar)).toMatchObject({
      x_axis: { label: "Team name" },
      y_axis: { label: "Spend (USD)" },
    });
    expect(dataOf(bar, answer)).toEqual({
      series: [{ name: "cli_runs", points: [{ x: "Atlas", y: 3 }] }],
    });
  });

  it("names the stages of a funnel, the axes of a heatmap and the parts of a scatter by their labels", () => {
    const funnel: Widget = {
      type: "funnel",
      metric: "m",
      stages: ["code_sessions", "pull_requests"],
    };
    const heatmap: Widget = {
      type: "heatmap",
      metric: "m",
      x: "team_name",
      y: "bucket",
      value: "code_sessions",
    };
    const scatter: Widget = {
      type: "scatter",
      metric: "m",
      x: "spend",
      y: "code_sessions",
      size: "pull_requests",
    };

    expect(
      dataOf(funnel, {
        columns: ["code_sessions", "pull_requests"],
        rows: [[9, 4]],
      })
    ).toEqual({
      stages: [
        { label: "Code sessions", value: 9 },
        { label: "Pull requests", value: 4 },
      ],
    });
    expect(renderOf(heatmap, "PQC")).toMatchObject({
      x_axis_label: "Team name",
      y_axis_label: "Date",
    });
    expect(renderOf(scatter)).toMatchObject({
      series: [{ name: "Code sessions", type: "scatter" }],
      x_axis: { label: "Spend (USD)" },
      y_axis: { label: "Code sessions" },
      size_label: "Pull requests",
    });
  });
});

describe("frontxBoard money columns", () => {
  const CURRENCIES: DashboardWidget["currencies"] = {
    spend: "USD",
    average: "USD",
    refund: "EUR",
  };

  function moneyCell(body: Widget) {
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      { ...widget("w", body), currencies: CURRENCIES },
    ]);
    return dashboardOf(board).layout.cells[0];
  }

  function moneyData(body: Widget, answer: MetricResult) {
    const cell = moneyCell(body);
    const data = compileTransform(bound(cell).data.transform).evaluate({
      response: frontxAnswer(answer, body),
    });
    return { format: cell.widget.value_format, data };
  }

  const shown = (
    value: unknown,
    format: ReturnType<typeof moneyData>["format"]
  ) => formatValue(value as number, format, "en");

  it.each<[string, number, string]>([
    ["spend", 12.5, "$12.50"],
    ["average", 1234.56, "$1,234.56"],
    ["refund", 9.5, "€9.50"],
  ])(
    "shows a stat of %s %s as %s, every cent kept",
    (value, answered, text) => {
      const stat: Widget = { type: "stat", metric: "m", value };

      const { format, data } = moneyData(stat, {
        columns: [value],
        rows: [[answered]],
      });

      expect(shown((data as { value: number }).value, format)).toBe(text);
    }
  );

  it("draws a chart of money in the whole units the run answers, beside a target in the same units", () => {
    const line: Widget = {
      type: "line",
      metric: "m",
      x: "team",
      y: "spend",
      target: { value: 20 },
    };

    const { format, data } = moneyData(line, {
      columns: ["team", "spend"],
      rows: [
        ["Atlas", 12.5],
        ["Borealis", null],
      ],
    });

    expect(format).toEqual({ value_type: "currency", currency: "USD" });
    expect(data).toEqual({
      series: [
        {
          name: "Spend",
          points: [
            { x: "Atlas", y: 12.5 },
            { x: "Borealis", y: null },
          ],
        },
      ],
    });
    expect(moneyCell(line).widget.render).toMatchObject({
      reference_lines: [{ value: 20 }],
    });
  });

  it("gives a money table column its currency and the exact amount, and leaves the others", () => {
    const table: Widget = {
      type: "table",
      metric: "m",
      columns: ["team", "spend", "runs"],
    };

    const { data } = moneyData(table, {
      columns: ["team", "spend", "runs"],
      rows: [["Atlas", 1234.56, 12.345]],
    });

    expect(moneyCell(table).widget.render).toMatchObject({
      columns: [
        { key: "c0", title: "Team" },
        {
          key: "c1",
          title: "Spend",
          value_format: { value_type: "currency", currency: "USD" },
        },
        { key: "c2", title: "Runs" },
      ],
    });
    expect(data).toEqual({ rows: [["Atlas", 1234.56, 12.3]], total_rows: 1 });
  });

  it("colours a heatmap of money by the exact amount, every cent kept", () => {
    const heatmap: Widget = {
      type: "heatmap",
      metric: "m",
      x: "team",
      y: "day",
      value: "spend",
    };

    const { format, data } = moneyData(heatmap, {
      columns: ["team", "day", "spend"],
      rows: [["Atlas", "Mon", 12.34]],
    });

    expect(format).toEqual({ value_type: "currency", currency: "USD" });
    expect(data).toEqual({
      rows: [{ x: "Atlas", y: "Mon", value: 12.34 }],
      x_order: ["Atlas"],
      y_order: ["Mon"],
    });
  });

  it("gives no currency to columns of two currencies, and none to a column without money", () => {
    const funnel: Widget = {
      type: "funnel",
      metric: "m",
      stages: ["average", "refund"],
    };
    const bar: Widget = { type: "bar", metric: "m", x: "team", y: "runs" };

    expect(moneyCell(funnel).widget).not.toHaveProperty("value_format");
    expect(moneyCell(bar).widget).not.toHaveProperty("value_format");
  });
});

describe("frontxBoard names and lines it reads from the listed widget", () => {
  function onlyCell(body: Widget, listed: Partial<DashboardWidget> = {}) {
    const board = frontxBoard("board", read([{ widget: "w" }]), [
      { ...widget("w", body), ...listed },
    ]);
    return dashboardOf(board).layout.cells[0];
  }

  it("names a column called after an object key by its own words, with no format", () => {
    const line: Widget = {
      type: "line",
      metric: "m",
      x: "constructor",
      y: "valueOf",
    };

    const cell = onlyCell(line, { labels: {}, units: {}, currencies: {} });

    expect(cell.widget.render).toMatchObject({
      x_axis: { label: "Constructor" },
      y_axis: { label: "ValueOf" },
    });
    expect(cell.widget).not.toHaveProperty("value_format");
  });

  it.each<[string, unknown]>([
    ["a number", 7],
    ["a list", ["Merge commits excluded"]],
    ["an object", { text: "Merge commits excluded" }],
  ])(
    "draws no line under the title for a stored description that is %s",
    (_, description) => {
      const stat = {
        type: "stat",
        metric: "m",
        value: "runs",
        description,
      } as unknown as Widget;

      expect(onlyCell(stat).widget).not.toHaveProperty("subtitle");
    }
  );

  it("cuts a long description by character and never inside an emoji", () => {
    const stat = (description: string): Widget => ({
      type: "stat",
      metric: "m",
      value: "runs",
      description,
    });

    expect(onlyCell(stat("😀".repeat(160))).widget.subtitle).toBe(
      "😀".repeat(160)
    );
    expect(onlyCell(stat("😀".repeat(161))).widget.subtitle).toBe(
      `${"😀".repeat(159)}…`
    );
  });
});

describe("a table with progress columns", () => {
  const body: Widget = {
    type: "table",
    metric: "m",
    columns: [
      "team",
      { column: "used", show: "progress", of: "bought" },
      { column: "used", show: "progress", of: 100 },
    ],
  };
  const answer: MetricResult = {
    columns: ["team", "used", "bought"],
    rows: [
      ["Atlas", 42, 50],
      ["Borealis", 60, 50],
      ["Cobalt", -5, 50],
      ["Dune", 5, 0],
      ["Ember", null, 50],
      ["Fjord", 5, null],
    ],
  };
  const [cell] = dashboardOf(
    frontxBoard("board", read([{ widget: "w" }]), [
      { ...widget("w", body), percents: ["used"] },
    ])
  ).layout.cells;
  type Grid = Parameters<typeof checkGrid>;

  it("draws each value as its share of its target, from 0 up and above the target too", () => {
    const data = compileTransform(bound(cell).data.transform).evaluate({
      response: frontxAnswer(answer, body),
    }) as Grid[1];

    expect(
      checkGrid(cell.widget.render as unknown as Grid[0], data)
    ).toBeNull();
    expect(data.rows).toEqual([
      ["Atlas", 0.84, 0.42],
      ["Borealis", 1.2, 0.6],
      ["Cobalt", 0, 0],
      ["Dune", null, 0.05],
      ["Ember", null, null],
      ["Fjord", null, 0.05],
    ]);
  });

  it("titles a progress column by its value, with no number format and room for its bar", () => {
    const [alone] = dashboardOf(
      frontxBoard("board", read([{ widget: "w" }]), [
        widget("w", {
          ...body,
          columns: ["team", { column: "used", show: "progress", of: "bought" }],
        }),
      ])
    ).layout.cells;

    expect(
      (alone.widget.render as { columns: unknown[] }).columns.slice(1)
    ).toEqual([
      {
        key: "c1",
        title: "Used",
        kind: "progress",
        above_one: "full",
        width: 160,
      },
    ]);
  });

  it("names the target of each progress column that reads the same value as another", () => {
    expect(
      (cell.widget.render as { columns: unknown[] }).columns.slice(1)
    ).toEqual([
      {
        key: "c1",
        title: "Used of Bought",
        kind: "progress",
        above_one: "full",
        width: 160,
      },
      {
        key: "c2",
        title: "Used of 100",
        kind: "progress",
        above_one: "full",
        width: 160,
      },
    ]);
  });
});
