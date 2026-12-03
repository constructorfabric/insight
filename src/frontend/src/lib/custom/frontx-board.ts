import {
  DASHBOARD_TYPE_ID,
  DATA_WIDGET_TYPE_ID,
  WIDGET_BASE_TYPE_ID,
  uuidv5,
} from "@gears-frontx/frontx-dashboard-root";
import type {
  Dashboard as FrontxDashboard,
  DashboardCell,
  DashboardRequest,
  ServedFile,
  WidgetInstance,
} from "@gears-frontx/frontx-dashboard-root/contract";
import catalog from "@gears-frontx/frontx-dashboard-root/served/catalog.gts.json";

import {
  dashboardWidgetPath,
  type DashboardItem,
  type DashboardRead,
  type DashboardWidget,
  type MetricResult,
  type Target,
  type Widget,
  type WidgetSize,
} from "@/api/custom-client";
import { BAR_MAX_PX } from "@/components/chart-series";
import { runOptions } from "@/lib/custom/board-range";
import { dashboardItems } from "@/lib/custom/dashboard-items";
import { drawsBucket } from "@/lib/custom/draws-bucket";
import { dailyBuckets } from "@/lib/custom/time-range";
import { widgetSize } from "@/lib/custom/widget-size";
import { formatTableDate, HOURS_UNIT } from "@/lib/format";

export interface FrontxBoard {
  dashboardId: string;
  file: ServedFile;
  runs: ReadonlyMap<string, { dashboard: string; widget: DashboardWidget }>;
  widgets: ReadonlyMap<string, DashboardWidget>;
  places: ReadonlyMap<string, number>;
}

export interface FrontxAnswer extends MetricResult {
  at: Record<string, number>;
  distinct: Record<string, unknown[]>;
  seriesGrid: unknown[][];
  shownRows: unknown[][];
  previous?: FrontxAnswer | null;
}

// INVARIANT: FrontX grid data holds at most 500 rows, and a longer list fails the cell.
const TABLE_ROWS = 500;

// INVARIANT: FrontX treemap data holds 1 to 60 items, labels of 1 to 80 characters and groups of 1 to 40.
const TREEMAP_ITEMS = 60;
const TREEMAP_LABEL = 80;
const TREEMAP_GROUP = 40;

// INVARIANT: a FrontX funnel stage label holds 1 to 80 characters.
const FUNNEL_LABEL = 80;

// INVARIANT: a FrontX series_tones name holds 1 to 64 characters, and one other name fails the cell.
const TONE_NAME = 64;

const NO_NAME = "—";

const NAMESPACE = uuidv5("insight.custom.dashboards");

const cel = JSON.stringify;

const column = (name: string) => `int(response.at[${cel(name)}])`;

// WORKAROUND: a value_format fixes its decimals, and the current stat and table show at most one decimal
// from 10 up and two below. CEL has no round.
const rounded = (value: string) =>
  `cel.bind(n, ${value}, cel.bind(k, n >= 10.0 || n <= -10.0 ? 10.0 : 100.0, double(int(n * k + (n < 0.0 ? -0.5 : 0.5))) / k))`;

// INVARIANT: a plain-number label writes one decimal at most, as the current chart writes it; the bar, the point and the tooltip keep the value.
const ONE_DECIMAL_LABELS = { label_decimals: 1 } as const;

type Rounding = (value: string) => string;

// WORKAROUND: CEL types both ternary branches alike, so a nullable number goes through dyn.
// INVARIANT: an Insight percent column holds 0 to 100, and a FrontX percent format reads a fraction.
const number = (row: string, at: string, percent = false, round?: Rounding) => {
  const value = `double(${row}[${at}])`;
  return `(${row}[${at}] == null ? dyn(null) : dyn(${round ? round(value) : value}${percent ? " / 100.0" : ""}))`;
};

type ValueFormat = NonNullable<WidgetInstance["value_format"]>;

type FormatOf = (...columns: string[]) => ValueFormat | undefined;

const PERCENT = { value_type: "percent" } as const;

const SINCE_PREVIOUS = "since the previous period";

const isPercent = (format: ValueFormat | undefined) =>
  format?.value_type === "percent";

const isDuration = (format: ValueFormat | undefined) =>
  format?.value_type === "duration";

const formatted = (format: ValueFormat | undefined) =>
  format ? { value_format: format } : {};

const BARS = { max_bar_width: BAR_MAX_PX };

const EVERY_X_LABEL = {
  type: "category",
  tick_labels: "every",
  tick_angle: "auto",
} as const;

// INVARIANT: FrontX fixes a cell's format when it builds the board, so the format comes from the listed widget, not the run.
function formatOf({ percents = [], units = {} }: DashboardWidget): FormatOf {
  return (...columns) => {
    if (columns.every((name) => percents.includes(name))) return PERCENT;

    const unit = units[columns[0]];
    if (!unit || columns.some((name) => units[name] !== unit)) return undefined;
    // INVARIANT: an Insight duration in hours shows hours and minutes and never days, as the built-in metrics do.
    return unit === HOURS_UNIT
      ? { value_type: "duration", unit, compound: true, compound_from: unit }
      : { value_type: "duration", unit, compound: true };
  };
}

const DATE = cel(String.raw`^\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])`);

const MONTHS = cel(
  "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split(" ")
);

// INVARIANT: the current table links a cell whose whole text is an http or https address.
const LINK = cel(String.raw`^https?://\S+$`);

const linked = (value: string) =>
  `(type(${value}) == string && ${value}.matches(${LINK}) ? dyn({'text': ${value}, 'href': ${value}}) : dyn(${value}))`;

// WORKAROUND: the FrontX grid writes up to three decimals, and the current table rounds a plain number as `rounded` does.
const tableCell = (value: string) =>
  `(type(${value}) == double || type(${value}) == int ? dyn(${rounded(`double(${value})`)}) : ${linked(value)})`;

const isDate = (value: string) =>
  `(type(${value}) == string && ${value}.matches(${DATE}))`;

const datedX = `response.rows.filter(r, ${isDate("r[x]")}).map(r, r[x])`;

const spansYears = `cel.bind(ys, ${datedX}.map(d, d.substring(0, 4)), ys.exists(yr, yr != ys[0]))`;

const monthly = `cel.bind(ds, ${datedX}, size(ds) > 1 && ds.all(d, d.substring(8, 10) == '01'))`;

// INVARIANT: `w` tells whether the x dates span more than one year, and `m` whether two or more fall each on a first of the month.
const dated = (body: string) =>
  `cel.bind(w, ${spansYears}, cel.bind(m, ${monthly}, ${body}))`;

// WORKAROUND: a FrontX category axis writes a date as it arrives, and the current chart writes `Nov 3`. A monthly bucket shows as `Nov 2026`.
const shortDate = (value: string) => {
  const month = `${MONTHS}[int(${value}.substring(5, 7)) - 1] + ' '`;
  const year = `${value}.substring(0, 4)`;
  const day = `string(int(${value}.substring(8, 10))) + (w ? ', ' + ${year} : '')`;
  return `(${isDate(value)} ? dyn(${month} + (m ? ${year} : ${day})) : ${value})`;
};

function dataWidgetId(type: string, key: string): string {
  return `${DATA_WIDGET_TYPE_ID}frontx.dashboard.widget.${type}.v1~${uuidv5(key, NAMESPACE)}`;
}

function markdownId(key: string): string {
  return `${WIDGET_BASE_TYPE_ID}frontx.dashboard.widget.markdown_card.v1~${uuidv5(key, NAMESPACE)}`;
}

const runPath = (dashboard: string, widget: string) =>
  `${dashboardWidgetPath(dashboard, widget)}/run`;

function runRequest(
  dashboard: string,
  widget: DashboardWidget,
  windowed: boolean
): DashboardRequest {
  const path = runPath(dashboard, widget.id);
  if (windowed && widget.clock) {
    return {
      method: "POST",
      path,
      body: { bucket: drawsBucket(widget.body) },
      variables: { range: "range" },
    };
  }

  const unwindowed = runOptions(widget, undefined);
  return unwindowed
    ? { method: "POST", path, body: unwindowed }
    : { method: "POST", path };
}

interface Drawn {
  type: string;
  render: Record<string, unknown>;
  transform: string;
  value_format?: WidgetInstance["value_format"];
}

interface Note {
  note: string;
}

// INVARIANT: no chart sets drill_down to true. With it, FrontX draws a "Show data" row inside the cell under the frame's own actions.
type PointOf = (row: string, xAt: string, yAt: string) => string;

function chart(
  x: string,
  y: string,
  format: ValueFormat | undefined,
  render: Record<string, unknown>,
  series: (point: PointOf, value: string) => string
): Drawn {
  const point: PointOf = (row, xAt, yAt) =>
    `{'x': ${shortDate(`${row}[${xAt}]`)}, 'y': ${number(row, yAt, isPercent(format))}}`;

  return {
    ...formatted(format),
    type: "cartesian_chart",
    render: {
      x_axis: EVERY_X_LABEL,
      y_axis: { type: "value" },
      ...render,
    },
    transform: `cel.bind(x, ${column(x)}, ${dated(`cel.bind(y, ${column(y)}, {'series': ${series(point, cel(y))}})`)})`,
  };
}

function oneSeries(
  widget: { x: string; y: string },
  kind: string,
  format: ValueFormat | undefined,
  render: Record<string, unknown> = {}
): Drawn {
  return chart(
    widget.x,
    widget.y,
    format,
    {
      ...render,
      series: [{ name: widget.y, type: kind }],
      legend_position: "none",
    },
    (point, name) =>
      `[{'name': ${name}, 'points': response.rows.map(r, ${point("r", "x", "y")})}]`
  );
}

// INVARIANT: the transform binds `v` to one distinct value of the series column.
const seriesName = `(v == null || string(v) == '' ? ${cel(NO_NAME)} : string(v))`;

// INVARIANT: a blank series value draws as the dash, so its tone goes by the dash too.
function seriesTones(colors: Record<string, string>): Record<string, string> {
  return Object.fromEntries(
    Object.entries(colors)
      .map(([name, tone]) => [name === "" ? NO_NAME : name, tone])
      .filter(([name]) => [...name].length <= TONE_NAME)
  );
}

function seriesPerValue(
  widget: Widget & { x: string; y: string; series: string },
  format: ValueFormat | undefined,
  render: Record<string, unknown> = {}
): Drawn {
  const values = `response.distinct[${cel(widget.series)}]`;

  return chart(
    widget.x,
    widget.y,
    format,
    { ...render, legend_position: "bottom" },
    (point) =>
      `${values}.map(v, {'name': ${seriesName}, 'points': response.seriesGrid.filter(g, g[1] == v).map(g, ${point("g", "0", "2")})})`
  );
}

// INVARIANT: a target value is in the units a reader sees, and a FrontX percent axis reads a fraction.
function targetLines(
  target: Target | undefined,
  fraction: boolean
): Record<string, unknown> {
  if (!target) return {};

  const value = fraction ? target.value / 100 : target.value;
  return {
    reference_lines: [
      { value, ...(target.label ? { label: target.label } : {}) },
    ],
  };
}

// INVARIANT: the host adds `previous` only to the answer of a compared stat over a bounded range.
// INVARIANT: a change from 0 has no percent, so a stat that is not a percent gets no reference of 0, as the current stat shows no change.
function previousFigure(
  value: string,
  percent: boolean,
  round: boolean
): string {
  const previous = "response.previous";
  const figure = number(
    `${previous}.rows[0]`,
    "p",
    percent,
    round ? rounded : undefined
  );
  const comparable = percent
    ? figure
    : `cel.bind(f, ${figure}, type(f) == double && f == 0.0 ? dyn(null) : f)`;

  return `(!has(${previous}) || ${previous} == null || size(${previous}.rows) == 0 ? dyn(null) : cel.bind(p, int(${previous}.at[${cel(value)}]), ${comparable}))`;
}

const clipped = (text: string, most: number) =>
  `(size(${text}) > ${most} ? ${text}.substring(0, ${most - 1}) + '…' : ${text})`;

// INVARIANT: FrontX refuses an empty or too long treemap name, so a blank name is the dash and a long one ends in an ellipsis.
function treemapName(value: string, most: number, blank: string): string {
  return `(${value} == null || string(${value}) == '' ? ${blank} : dyn(${clipped(`string(${value})`, most)}))`;
}

function heatmap(
  widget: Widget & { type: "heatmap" },
  format: ValueFormat | undefined,
  daily: boolean
): Drawn {
  const labels = widget.labels !== false;
  const values = labels ? { show_cell_values: true } : {};
  const value = number(
    "r",
    "v",
    isPercent(format),
    isDuration(format) ? undefined : rounded
  );

  if (widget.y !== undefined) {
    return {
      ...formatted(format),
      type: "heatmap",
      render: values,
      transform: `cel.bind(x, ${column(widget.x)}, ${dated(`cel.bind(y, ${column(widget.y)}, cel.bind(v, ${column(widget.value)}, {'rows': response.rows.map(r, {'x': ${shortDate("r[x]")}, 'y': r[y], 'value': ${value}})}))`)})`,
    };
  }
  if (!daily) {
    return oneSeries({ x: widget.x, y: widget.value }, "bar", format, {
      ...BARS,
      value_labels: labels ? "always" : "never",
    });
  }

  return {
    ...formatted(format),
    type: "heatmap",
    render: { mode: "calendar", ...values },
    transform: `cel.bind(x, ${column(widget.x)}, cel.bind(v, ${column(widget.value)}, {'rows': response.rows.filter(r, ${isDate("r[x]")}).map(r, {'x': r[x].substring(0, 10), 'value': ${value}})}))`,
  };
}

function funnel(
  stages: readonly string[],
  format: ValueFormat | undefined,
  labels: boolean
): Drawn {
  const stage = (name: string) =>
    `{'label': ${cel(name.length > FUNNEL_LABEL ? `${name.slice(0, FUNNEL_LABEL - 1)}…` : name)}, 'value': size(response.rows) == 0 ? dyn(null) : cel.bind(v, ${column(name)}, ${number("response.rows[0]", "v", isPercent(format))})}`;

  return {
    ...formatted(format),
    type: "funnel_chart",
    render: labels ? {} : { value_labels: "never" },
    transform: `{'stages': [${stages.map(stage).join(", ")}]}`,
  };
}

function treemap(
  widget: Widget & { type: "treemap" },
  format: ValueFormat | undefined
): Drawn {
  const group =
    widget.group === undefined
      ? "null"
      : `cel.bind(g, ${column(widget.group)}, ${treemapName("r[g]", TREEMAP_GROUP, "dyn(null)")})`;
  const item = `{'label': ${treemapName("r[l]", TREEMAP_LABEL, cel(NO_NAME))}, 'value': ${number("r", "v", isPercent(format))}, 'group': ${group}}`;
  const empty = `[{'label': ${cel(NO_NAME)}, 'value': null, 'group': null}]`;

  return {
    ...formatted(format),
    type: "treemap_chart",
    render: {},
    transform: `cel.bind(l, ${column(widget.label)}, cel.bind(v, ${column(widget.value)}, cel.bind(items, response.shownRows.map(r, ${item}), {'items': size(items) == 0 ? ${empty} : items})))`,
  };
}

// INVARIANT: no chart sets drill_down to true.
function scatter(
  widget: Widget & { type: "scatter" },
  format: ValueFormat | undefined,
  xFormat: ValueFormat | undefined
): Drawn {
  const coordinate = (name: string, percent = false) =>
    `(r[${name}] == null ? dyn(null) : dyn(double(r[${name}])${percent ? " / 100.0" : ""}))`;
  const size =
    widget.size === undefined
      ? ""
      : `, 'size': (r[s] == null ? dyn(null) : dyn(double(r[s]) < 0.0 ? 0.0 : double(r[s])))`;
  const label =
    widget.label === undefined
      ? ""
      : `, 'label': (r[l] == null ? ${cel(NO_NAME)} : string(r[l]))`;
  const point = `{'x': ${coordinate("x", isPercent(xFormat))}, 'y': ${coordinate("y", isPercent(format))}${size}${label}}`;
  const drawnRows = "response.rows.filter(r, r[x] != null && r[y] != null)";

  const series =
    widget.series === undefined
      ? `[{'name': ${cel(widget.y)}, 'points': ${drawnRows}.map(r, ${point})}]`
      : `response.distinct[${cel(widget.series)}].map(v, {'name': ${seriesName}, 'points': ${drawnRows}.filter(r, r[g] == v).map(r, ${point})}).filter(t, size(t.points) > 0)`;
  const bindings: [string, string | undefined][] = [
    ["x", widget.x],
    ["y", widget.y],
    ["s", widget.size],
    ["l", widget.label],
    ["g", widget.series],
  ];
  const transform = bindings.reduceRight(
    (body, [name, read]) =>
      read === undefined ? body : `cel.bind(${name}, ${column(read)}, ${body})`,
    `{'series': ${series}}`
  );

  return {
    ...formatted(format),
    type: "cartesian_chart",
    render: {
      ...(widget.series === undefined
        ? {
            series: [{ name: widget.y, type: "scatter" }],
            legend_position: "none",
          }
        : { unlisted_type: "scatter", legend_position: "bottom" }),
      // INVARIANT: the FrontX scatter tooltip names x by the x axis label, and "x" without one.
      x_axis: { type: "value", label: widget.x, ...formatted(xFormat) },
      y_axis: { type: "value", label: widget.y },
      ...(widget.size === undefined ? {} : { size_label: widget.size }),
    },
    transform,
  };
}

function drawn(widget: Widget, format: FormatOf, daily: boolean): Drawn | Note {
  switch (widget.type) {
    case "table": {
      const formats = widget.columns.map((name) => format(name));
      const cellOf = (name: string, shown: ValueFormat | undefined) => {
        const at = `r[${column(name)}]`;
        if (isPercent(shown)) return number("r", column(name), true, rounded);
        return isDuration(shown) ? linked(at) : tableCell(at);
      };
      return {
        type: "grid",
        render: {
          columns: widget.columns.map((name, index) => ({
            key: `c${index}`,
            title: name,
            ...formatted(formats[index]),
          })),
          column_widths: "content",
          page_sizes: [TABLE_ROWS],
        },
        transform: `{'rows': response.shownRows.map(r, [${widget.columns.map((name, index) => cellOf(name, formats[index])).join(", ")}]), 'total_rows': size(response.rows)}`,
      };
    }
    case "line":
    case "area": {
      const shown = format(widget.y);
      const lines = targetLines(widget.target, isPercent(shown));
      const labels = widget.labels !== false;
      const values = labels
        ? { point_labels: "always", ...(shown ? {} : ONE_DECIMAL_LABELS) }
        : {};
      if (!widget.series) {
        return oneSeries(widget, widget.type, shown, { ...lines, ...values });
      }
      // INVARIANT: lines can meet at one x, where no step parts their labels, so only a stacked area writes its totals.
      return seriesPerValue({ ...widget, series: widget.series }, shown, {
        ...lines,
        unlisted_type: widget.type,
        ...(widget.type === "area"
          ? { unlisted_stack_group: widget.series, ...values }
          : {}),
      });
    }
    case "bar": {
      const shown = format(widget.y);
      const share = widget.series !== undefined && widget.stack === "percent";
      const labels = widget.labels !== false;
      // WORKAROUND: a FrontX value label wraps at a space to its bar's width, so a two-part duration over a capped bar takes two lines.
      const width = labels && isDuration(shown) ? {} : BARS;
      const render = {
        ...width,
        ...(labels && !shown ? ONE_DECIMAL_LABELS : {}),
        ...(widget.colors ? { series_tones: seriesTones(widget.colors) } : {}),
        ...(widget.horizontal ? { orientation: "horizontal" } : {}),
        ...(share ? { stack_mode: "percent" } : {}),
        ...targetLines(widget.target, isPercent(shown) || share),
      };
      if (widget.series) {
        return seriesPerValue({ ...widget, series: widget.series }, shown, {
          ...render,
          unlisted_stack_group: widget.series,
          ...(labels ? { value_labels: "always", stack_labels: "total" } : {}),
        });
      }
      return oneSeries(widget, "bar", shown, {
        ...render,
        value_labels: labels ? "always" : "never",
      });
    }
    case "stat": {
      const shown = format(widget.value);
      const percent = isPercent(shown);
      // INVARIANT: the current stat writes a duration from the exact value, and a rounded value can lose a part.
      const round = !isDuration(shown);
      const reference = widget.compare
        ? `, 'reference_value': ${previousFigure(widget.value, percent, round)}`
        : "";
      return {
        type: "metric_card",
        ...formatted(shown),
        render: {
          ...(widget.label ? { value_label: widget.label } : {}),
          null_value: "dash",
          ...(widget.compare
            ? {
                better: widget.compare.better ?? "higher",
                reference_display: "change",
                reference_label: SINCE_PREVIOUS,
              }
            : {}),
        },
        transform: `size(response.rows) == 0 ? dyn({}) : dyn(cel.bind(v, ${column(widget.value)}, {'value': ${number("response.rows[0]", "v", percent, round ? rounded : undefined)}${reference}}))`,
      };
    }
    case "pie": {
      const shown = format(widget.value);
      return {
        type: "pie_chart",
        ...formatted(shown),
        render: {
          radius: ["80%"],
          legend_position: "right",
          ...(widget.labels !== false ? { slice_labels: "share" } : {}),
        },
        transform: `cel.bind(l, ${column(widget.label)}, cel.bind(v, ${column(widget.value)}, {'slices': response.rows.map(r, {'label': (r[l] == null ? dyn(${cel(NO_NAME)}) : dyn(r[l])), 'value': ${number("r", "v", isPercent(shown))}})}))`,
      };
    }
    case "heatmap":
      return heatmap(widget, format(widget.value), daily);
    case "funnel":
      return funnel(
        widget.stages,
        format(...widget.stages),
        widget.labels !== false
      );
    case "treemap":
      return treemap(widget, format(widget.value));
    case "scatter":
      return scatter(widget, format(widget.y), format(widget.x));
    default:
      return { note: UNKNOWN };
  }
}

// INVARIANT: markPoint in mark-point.ts maps a picked row of these charts back to the widget's rows. A funnel stage is a column, so it has no rows of its own.
const PICKABLE = new Set([
  "cartesian_chart",
  "pie_chart",
  "heatmap",
  "treemap_chart",
]);

const pickable = (shape: Drawn): Drawn =>
  PICKABLE.has(shape.type)
    ? { ...shape, render: { ...shape.render, drill_down: "host" } }
    : shape;

const EMPTY_WINDOW = "Nothing in this window. Try a wider range.";

const NO_DATA = "No data.";

function widgetCell(
  dashboard: string,
  widget: DashboardWidget,
  shape: Drawn,
  key: string,
  windowed: boolean,
  size: WidgetSize
): DashboardCell {
  const title = widget.body.title ?? widget.name;
  const instance = (role: string): WidgetInstance => ({
    id: dataWidgetId(shape.type, `${dashboard}/${key}/${role}`),
    title,
    ...(windowed && !widget.clock ? { description: "All time" } : {}),
    render: shape.render,
    ...(shape.value_format ? { value_format: shape.value_format } : {}),
    empty_text: windowed && widget.clock ? EMPTY_WINDOW : NO_DATA,
    data: {
      request: runRequest(dashboard, widget, windowed),
      transform: shape.transform,
    },
  });

  if (widget.body.type === "stat") {
    return { size, height: "low", widget: instance("cell") };
  }
  return {
    size,
    height: "high",
    widget: instance("cell"),
    larger_view: instance("larger"),
  };
}

// INVARIANT: an Insight heading or text is plain text, so its whitespace collapses as in HTML and no ASCII punctuation is markdown.
const plain = (text: string) =>
  text
    .replace(/\s+/g, " ")
    .trim()
    .replace(/[!-/:-@[-`{-~]/g, "\\$&");

const GONE = plain("This widget is no longer on the dashboard.");

const UNKNOWN = plain("Unknown widget type.");

function noteCell(
  dashboard: string,
  key: string,
  render: { body: string; tone?: "destructive" },
  title?: string
): DashboardCell {
  return {
    size: "medium",
    height: "low",
    widget: {
      id: markdownId(`${dashboard}/${key}`),
      ...(title ? { title } : {}),
      render,
    },
  };
}

// INVARIANT: a markdown_card refuses an empty body, and a blank Insight text shows nothing.
function proseCells(
  dashboard: string,
  key: string,
  text: string,
  render: { body: string; heading_style?: "section" }
): DashboardCell[] {
  if (!text.trim()) return [];

  return [
    {
      size: "large",
      frame: false,
      widget: {
        id: markdownId(`${dashboard}/${key}`),
        render,
      },
    },
  ];
}

// INVARIANT: a cell id comes from its item without its size and the item's repeat count, not its position, so an insert or a resize keeps the cells drawn.
function itemKeys(items: DashboardItem[]): string[] {
  const seen = new Map<string, number>();

  return items.map((item) => {
    const key = JSON.stringify(
      "widget" in item ? { widget: item.widget } : item
    );
    const repeat = seen.get(key) ?? 0;
    seen.set(key, repeat + 1);
    return `${key}/${repeat}`;
  });
}

export function frontxBoard(
  id: string,
  read: DashboardRead,
  widgets: DashboardWidget[],
  range?: string,
  picks = false
): FrontxBoard {
  const byId = new Map(widgets.map((widget) => [widget.id, widget]));
  const windowed = (read.body.time_ranges ?? []).length > 0;
  const daily = dailyBuckets(range);

  const items = dashboardItems(read.body);
  const keys = itemKeys(items);
  const drawnWidgets = new Map<string, DashboardWidget>();
  const places = new Map<string, number>();

  const cells = items.flatMap((item, index) => {
    const key = keys[index];
    if ("heading" in item) {
      return proseCells(id, key, item.heading, {
        body: `## ${plain(item.heading)}`,
        heading_style: "section",
      });
    }
    if ("text" in item) {
      return proseCells(id, key, item.text, { body: plain(item.text) });
    }

    const widget = byId.get(item.widget);
    if (!widget) {
      return [noteCell(id, key, { body: GONE, tone: "destructive" })];
    }

    const shape = drawn(widget.body, formatOf(widget), daily);
    if ("note" in shape) {
      return [
        noteCell(
          id,
          key,
          { body: shape.note },
          widget.body.title ?? widget.name
        ),
      ];
    }

    const cell = widgetCell(
      id,
      widget,
      picks ? pickable(shape) : shape,
      key,
      windowed,
      widgetSize(item.size)
    );
    drawnWidgets.set(cell.widget.id, widget);
    places.set(cell.widget.id, index);
    if (cell.larger_view) drawnWidgets.set(cell.larger_view.id, widget);
    return [cell];
  });

  const dashboardId = `${DASHBOARD_TYPE_ID}${uuidv5(id, NAMESPACE)}`;
  const dashboard: FrontxDashboard = {
    id: dashboardId,
    title: read.body.title || read.name,
    // INVARIANT: Insight draws two medium cells in a row, and a flexible grid packs three.
    layout: { cells, flexible: false },
  };

  return {
    dashboardId,
    file: {
      types: catalog.types,
      instances: [...catalog.instances, { ...dashboard }],
    },
    runs: new Map(
      widgets.map((widget) => [
        runPath(id, widget.id),
        { dashboard: id, widget },
      ])
    ),
    widgets: drawnWidgets,
    places,
  };
}

// INVARIANT: FrontX fails a whole treemap on one value below 0, and a tile of 0 or below has no area.
function largestRows(result: MetricResult, value: string): unknown[][] {
  const at = result.columns.indexOf(value);
  const size = (row: unknown[]) => {
    const amount = Number(row[at]);
    return row[at] == null || !Number.isFinite(amount) ? -Infinity : amount;
  };

  return result.rows
    .filter((row) => row[at] == null || size(row) > 0)
    .toSorted((a, b) => size(b) - size(a))
    .slice(0, TREEMAP_ITEMS);
}

// WORKAROUND: CEL has no list indexOf, no group function, no sort and no slice, so the answer carries
// each column's position, its distinct values in the order the current stacked chart uses, and the rows a cell shows:
// the first rows of a table, or the largest tiles of a treemap.
// INVARIANT: FrontX data holds text, numbers and null only, so any other value goes as its text, as the current chart and table write it.
const scalar = (value: unknown) =>
  value === null || typeof value === "string" || typeof value === "number"
    ? value
    : String(value);

// INVARIANT: a FrontX grid sorts a cell by its value, so a date cell keeps the warehouse text, which sorts as its date.
const tableValue = (value: unknown) => {
  const text = formatTableDate(value);
  return text === null ? value : { text, value };
};

export function frontxAnswer(
  answer: MetricResult,
  widget: Widget
): FrontxAnswer {
  const result = {
    ...answer,
    rows: answer.rows.map((row) => row.map(scalar)),
  };
  const at = Object.fromEntries(
    result.columns.map((name, index) => [name, index])
  );
  const label = (value: unknown) => String(value ?? "—");
  const distinct = Object.fromEntries(
    result.columns.map((name, index) => [
      name,
      [...new Set(result.rows.map((row) => row[index]))].sort((a, b) =>
        label(a).localeCompare(label(b), "en", { numeric: true })
      ),
    ])
  );

  return {
    ...result,
    at,
    distinct,
    seriesGrid: seriesGrid(result, widget),
    shownRows:
      widget.type === "treemap"
        ? largestRows(result, widget.value)
        : result.rows.slice(0, TABLE_ROWS).map((row) => row.map(tableValue)),
  };
}

// WORKAROUND: a FrontX category axis orders its categories as the series first deliver them, and CEL has no sum,
// so each series carries every x in row order, with the rows it repeats at one x added up, as the current stacked chart does.
function seriesGrid(result: MetricResult, widget: Widget): unknown[][] {
  if (widget.type !== "line" && widget.type !== "area" && widget.type !== "bar")
    return [];
  if (widget.series === undefined) return [];

  const xAt = result.columns.indexOf(widget.x);
  const seriesAt = result.columns.indexOf(widget.series);
  const yAt = result.columns.indexOf(widget.y);
  if (xAt < 0 || seriesAt < 0 || yAt < 0) return [];

  const sums = new Map<unknown, Map<unknown, number | null>>();
  for (const row of result.rows) {
    const atX = sums.get(row[seriesAt]) ?? new Map<unknown, number | null>();
    sums.set(row[seriesAt], atX);

    const before = atX.get(row[xAt]) ?? null;
    const amount = row[yAt] == null ? Number.NaN : Number(row[yAt]);
    atX.set(
      row[xAt],
      Number.isFinite(amount) ? (before ?? 0) + amount : before
    );
  }

  const xs = [...new Set(result.rows.map((row) => row[xAt]))];
  return xs.flatMap((x) =>
    [...sums].map(([value, atX]) => [x, value, atX.get(x) ?? null])
  );
}
