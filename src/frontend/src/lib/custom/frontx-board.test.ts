import type { Dashboard as FrontxDashboard } from "@gears-frontx/frontx-dashboard-root/contract";
import { describe, expect, it } from "vitest";

import type {
  DashboardItem,
  DashboardRead,
  DashboardWidget,
  DurationUnit,
  MetricResult,
  Widget,
} from "@/api/custom-client";
import { groupedNumber } from "@/components/custom/chart-format";
import { formatMetricValue, formatTableDate } from "@/lib/format";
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
  }),
  pie: widget(
    "pie",
    { type: "pie", metric: "m", label: "state", value: "count" },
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
          tone: "destructive",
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

  it("draws a heading as a section heading and a text as plain prose", () => {
    const [heading, text] = cells([
      { heading: "Throughput" },
      { text: "Some words" },
    ]);

    expect(heading.widget.render).toEqual({
      body: "## Throughput",
      heading_style: "section",
    });
    expect(text.widget.render).toEqual({ body: "Some words" });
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

  it("gives a stat cell a low frame and every other widget a larger view", () => {
    const [stat] = cells([{ widget: "stat" }]);
    const [line] = cells([{ widget: "line" }]);

    expect(stat).toMatchObject({ size: "medium", height: "low" });
    expect(stat).not.toHaveProperty("larger_view");
    expect(line).toMatchObject({ size: "medium", height: "high" });
    expect(line.larger_view).toMatchObject({
      title: line.widget.title,
      render: line.widget.render,
    });
  });

  it.each([
    ["stat", "small", "low"],
    ["stat", "large", "low"],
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

  it("sizes each cell by its own widget alone, whatever stands beside it", () => {
    const items: DashboardItem[] = [
      { widget: "stat" },
      { widget: "line" },
      { widget: "stat" },
      { widget: "stat" },
      { heading: "Next" },
      { widget: "stat" },
      { widget: "gone" },
      { widget: "pie" },
      { widget: "stat" },
      { widget: "line" },
      { widget: "pie" },
      { widget: "stat" },
    ];
    const sizeOf = ({ size, height }: { size: string; height?: string }) => ({
      size,
      height,
    });
    const alone = (item: DashboardItem) => sizeOf(cells([item])[0]);

    expect(cells(items).map(sizeOf)).toEqual(items.map(alone));
    expect(alone({ widget: "stat" })).toEqual({
      size: "medium",
      height: "low",
    });
    expect(alone({ widget: "gone" })).toEqual({
      size: "medium",
      height: "low",
    });
    expect(alone({ widget: "line" })).toEqual({
      size: "medium",
      height: "high",
    });
    expect(alone({ widget: "pie" })).toEqual({
      size: "medium",
      height: "high",
    });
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
      value_labels: "never",
      legend_position: "none",
      max_bar_width: 24,
    });
    expect(stacked.widget.render).toMatchObject({
      legend_position: "bottom",
      unlisted_stack_group: "outcome",
      max_bar_width: 24,
      value_labels: "always",
      stack_labels: "total",
    });
    expect(stacked.widget.render).not.toHaveProperty("series");
    expect(bar.widget.render).not.toHaveProperty("unlisted_stack_group");
    expect(plain.widget.render).not.toHaveProperty("unlisted_stack_group");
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
      { point_labels: "always", unlisted_stack_group: "team" },
      "point_labels",
    ],
    [
      "a pie, as each slice's share",
      { type: "pie", metric: "m", label: "state", value: "count" },
      { slice_labels: "share" },
      "slice_labels",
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

  it("writes the values of a calendar heatmap by default, and none with labels false", () => {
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
      show_cell_values: true,
    });
    expect(off.widget.render).toEqual({ mode: "calendar" });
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

  it("keeps a labelled duration bar at its full width, so each two-part label stays on one line", () => {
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
    expect(withoutLabels.widget.render).toMatchObject({ max_bar_width: 24 });
  });

  it("writes one total over each stack of a labelled stacked bar, as the current chart does", () => {
    const board = frontxBoard("board", read([{ widget: "s" }]), [
      widget("s", { ...WIDGETS.stacked.body, labels: true } as Widget),
    ]);
    const [cell] = dashboardOf(board).layout.cells;

    expect(cell.widget.render).toMatchObject({
      unlisted_stack_group: "outcome",
      value_labels: "always",
      stack_labels: "total",
    });
  });

  it("labels every x of a line, an area and a bar, and lets FrontX turn the labels only when they do not fit level", () => {
    const [line, area, bar, stacked] = cells([
      { widget: "line" },
      { widget: "area" },
      { widget: "bar" },
      { widget: "stacked" },
    ]);

    for (const cell of [line, area, bar, stacked]) {
      expect(cell.widget.render, cell.widget.title).toMatchObject({
        x_axis: { type: "category", tick_labels: "every", tick_angle: "auto" },
      });
    }
  });

  it("sends the picked marks of a chart cell and its larger view to the host when the board takes picks, and of no other cell", () => {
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
    const drawnWith = (picks: boolean) =>
      dashboardOf(
        frontxBoard(
          "board",
          read(items.map((id) => ({ widget: id }))),
          [...ALL, heatmap, funnel],
          undefined,
          picks
        )
      ).layout.cells.map((cell) =>
        [cell.widget, cell.larger_view].map(
          (instance) => instance && "drill_down" in instance.render
        )
      );

    expect(drawnWith(true)).toEqual([
      [true, true],
      [true, true],
      [true, true],
      [true, true],
      [false, false],
      [false, undefined],
      [false, false],
    ]);
    expect(drawnWith(false).flat().some(Boolean)).toBe(false);
    const [line] = dashboardOf(
      frontxBoard("board", read([{ widget: "line" }]), ALL, undefined, true)
    ).layout.cells;
    expect(line.widget.render).toMatchObject({ drill_down: "host" });
  });

  it("draws every x column on a category axis, as the current chart does, and titles no axis", () => {
    const [line, bar, stacked] = cells([
      { widget: "line" },
      { widget: "bar" },
      { widget: "stacked" },
    ]);

    expect(line.widget.render).toMatchObject({
      x_axis: { type: "category" },
      y_axis: { type: "value" },
    });
    expect(line.widget.render).not.toHaveProperty("drill_down");
    expect(bar.widget.render).toMatchObject({
      x_axis: { type: "category" },
      y_axis: { type: "value" },
    });
    for (const cell of [line, bar, stacked]) {
      const render = cell.widget.render as Record<string, object>;
      expect(render.x_axis, cell.widget.title).not.toHaveProperty("label");
      expect(render.y_axis, cell.widget.title).not.toHaveProperty("label");
    }
  });

  it("sizes each table column to its widest value, and shows every row a table gets on one page", () => {
    const [table] = cells([{ widget: "table" }]);

    expect(table.widget.render).toEqual({
      columns: [
        { key: "c0", title: "bucket" },
        { key: "c1", title: "deploys" },
      ],
      column_widths: "content",
      page_sizes: [500],
    });
  });

  it("draws a pie whole, with its legend beside it", () => {
    const [pie] = cells([{ widget: "pie" }]);

    expect(pie.widget.render).toEqual({
      radius: ["80%"],
      legend_position: "right",
      slice_labels: "share",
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
      null_value: "dash",
    });
    expect(bare.widget.render).toEqual({ null_value: "dash" });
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
      layout: { flexible: false },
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
    });
  });
});

function drawnData(
  body: Widget,
  percents: string[],
  answer: MetricResult,
  range?: string,
  units?: DashboardWidget["units"]
) {
  const board = frontxBoard(
    "board",
    read([{ widget: "w" }]),
    [{ ...widget("w", body), percents, units }],
    range
  );
  const [cell] = dashboardOf(board).layout.cells;
  const data = compileTransform(bound(cell).data.transform).evaluate({
    response: frontxAnswer(answer, body),
  });

  return { format: cell.widget.value_format, data };
}

describe("frontxBoard data", () => {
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
    expect(labelDecimals({ ...bar, labels: false })).toBeUndefined();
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
      series: [{ name: "open", points: [{ x: "Atlas", y: 2 }] }],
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
  const BAR: Widget = { type: "bar", metric: "m", x: "day", y: "runs" };
  const STACKED: Widget = { ...BAR, series: "outcome" };

  function xs(body: Widget, values: unknown[]): unknown[] {
    const columns = [
      body.type === "line" ? "bucket" : "day",
      "runs",
      "outcome",
    ];
    const rows = values.map((value) => [value, 1, "ok"]);
    const { data } = drawnData(body, [], { columns, rows });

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
    }
  );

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
      { series: [{ name: "rate", points: [{ x: "Oct 1", y: 0.5 }] }] },
    ],
    [
      "bar",
      { type: "bar", metric: "m", x: "team", y: "rate" },
      { columns: ["team", "rate"], rows: [["Atlas", 25]] },
      { series: [{ name: "rate", points: [{ x: "Atlas", y: 0.25 }] }] },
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
        { key: "c0", title: "team" },
        {
          key: "c1",
          title: "rate",
          value_format: { value_type: "percent" },
        },
        { key: "c2", title: "runs" },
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

  it.each([52, 0.0149, 12.345, 16_078.517, -52.4])(
    "writes the hours stat %d h in the hours and minutes of the built-in metrics, never in days",
    (value) => {
      const { format, data } = drawnData(
        LEAD,
        [],
        { columns: ["lead"], rows: [[value]] },
        undefined,
        { lead: "h" }
      );
      const shown = formatValue(
        (data as { value: number }).value,
        format,
        "en"
      );

      expect(partsOf(shown)).toEqual(
        partsOf(formatMetricValue(value, "decimal", "h"))
      );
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
      { series: [{ name: "wait", points: [{ x: "Oct 1", y: 50 }] }] },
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
      { rows: [{ x: "Atlas", y: "Mon", value: 5 }] },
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
        { key: "c0", title: "team" },
        {
          key: "c1",
          title: "wait",
          value_format: { value_type: "duration", unit: "s", compound: true },
        },
        {
          key: "c2",
          title: "rate",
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

  it("gives each series value the tone its bar widget names, and no tone without colors", () => {
    const toned: Widget = {
      type: "bar",
      metric: "m",
      x: "team",
      y: "n",
      series: "outcome",
      colors: { failed: "danger", ok: "success" },
    };
    const plain: Widget = { ...toned, colors: undefined };

    expect(renderOf(toned)).toMatchObject({
      series_tones: { failed: "danger", ok: "success" },
    });
    expect(renderOf(plain)).not.toHaveProperty("series_tones");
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
  ])("compares a stat with the previous period, %s", (_, body, render) => {
    expect(renderOf(body)).toEqual({
      value_label: "runs",
      null_value: "dash",
      reference_display: "change",
      reference_label: "since the previous period",
      ...render,
    });
  });

  it("leaves a stat that does not compare without a reference", () => {
    expect(renderOf(STAT)).toEqual({ value_label: "runs", null_value: "dash" });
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

  const BAR: Widget = { type: "bar", metric: "m", x: "team", y: "n" };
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
      unlisted_type: "area",
      unlisted_stack_group: "outcome",
      point_labels: "always",
      label_decimals: 1,
      x_axis: { type: "category", tick_labels: "every", tick_angle: "auto" },
      y_axis: { type: "value" },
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
      unlisted_type: "line",
      reference_lines: [{ value: 2 }],
      x_axis: { type: "category", tick_labels: "every", tick_angle: "auto" },
      y_axis: { type: "value" },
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

  it("draws a heatmap with a y column as a matrix of x by y", () => {
    const answer = {
      columns: ["bucket", "team", "n"],
      rows: [
        ["2026-11-03 00:00:00", "Atlas", 4],
        ["2026-11-04", "Borealis", null],
      ],
    };

    expect(cellOf(MATRIX, "PQC").widget.render).toEqual({
      show_cell_values: true,
    });
    expect(drawnData(MATRIX, [], answer, "PQC")).toEqual({
      format: undefined,
      data: {
        rows: [
          { x: "Nov 3", y: "Atlas", value: 4 },
          { x: "Nov 4", y: "Borealis", value: null },
        ],
      },
    });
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
      show_cell_values: true,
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
      series: [{ name: "n", type: "bar" }],
      x_axis: { type: "category" },
      max_bar_width: 24,
    });
    expect(drawnData(CALENDAR, [], answer, "PQC").data).toEqual({
      series: [{ name: "n", points: [{ x: "Nov 2", y: 9 }] }],
    });
  });

  it("draws each listed column of a funnel's one row as a stage, in the listed order", () => {
    const answer = {
      columns: ["merged", "opened", "reviewed"],
      rows: [[30, 100, null]],
    };

    expect(drawnData(FUNNEL, [], answer).data).toEqual({
      stages: [
        { label: "opened", value: 100 },
        { label: "reviewed", value: null },
        { label: "merged", value: 30 },
      ],
    });
    expect(
      drawnData(FUNNEL, [], { columns: answer.columns, rows: [] }).data
    ).toEqual({
      stages: [
        { label: "opened", value: null },
        { label: "reviewed", value: null },
        { label: "merged", value: null },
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
      series: [{ name: "hours", type: "scatter" }],
      x_axis: { type: "value", label: "size" },
      y_axis: { type: "value", label: "hours" },
      legend_position: "none",
      size_label: "comments",
    });
    expect(drawnData(body, [], answer).data).toEqual({
      series: [
        {
          name: "hours",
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
      data: { series: [{ name: "hours", points: [{ x: 0.4, y: 0.125 }] }] },
    });
    expect(cellOf(SCATTER, undefined, ["size"]).widget.render).toMatchObject({
      x_axis: { value_format: { value_type: "percent" } },
    });
    expect(drawnData(SCATTER, ["hours"], answer)).toEqual({
      format: { value_type: "percent" },
      data: { series: [{ name: "hours", points: [{ x: 40, y: 0.125 }] }] },
    });
    expect(cellOf(SCATTER, undefined, ["hours"]).widget.render).toMatchObject({
      x_axis: { type: "value", label: "size" },
    });
    expect(
      (
        cellOf(SCATTER, undefined, ["hours"]).widget.render as {
          x_axis: object;
        }
      ).x_axis
    ).not.toHaveProperty("value_format");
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
      unlisted_type: "scatter",
      x_axis: { type: "value", label: "size" },
      y_axis: { type: "value", label: "hours" },
      legend_position: "bottom",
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
