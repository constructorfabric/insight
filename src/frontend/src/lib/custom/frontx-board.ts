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
  type MetricTop,
  type SeriesColor,
  type SeriesNames,
  type TableWidget,
  type Target,
  type Widget,
  type WidgetSize,
  WIDGET_DESCRIPTION_MAX,
} from "@/api/custom-client";
import { BAR_MAX_PX } from "@/components/chart-series";
import {
  ALL_TIME,
  readsLastPeriod,
  runOptions,
} from "@/lib/custom/board-range";
import { BUCKET, columnName, own } from "@/lib/custom/column-name";
import { dashboardItems } from "@/lib/custom/dashboard-items";
import { drawsBucket, valueColumns } from "@/lib/custom/draws-bucket";
import { bucketGrain, dailyBuckets, type Grain } from "@/lib/custom/time-range";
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
  xOrder: unknown[];
  yOrder: unknown[];
  previous?: FrontxAnswer | null;
  previousRows?: unknown[][];
  sparkline?: (number | null)[];
  sparkline_labels?: string[];
  grain?: Grain;
}

// INVARIANT: FrontX grid data holds at most 500 rows, and a longer list fails the cell.
const TABLE_ROWS = 500;

// INVARIANT: a sparkline or a progress bar has no width of its own, so its column sets the least width of the cell.
const SPARKLINE_WIDTH = 120;
const PROGRESS_WIDTH = 160;

// INVARIANT: FrontX treemap data holds 1 to 60 items, labels of 1 to 80 characters and groups of 1 to 40.
const TREEMAP_ITEMS = 60;
const TREEMAP_LABEL = 80;
const TREEMAP_GROUP = 40;

// INVARIANT: a FrontX funnel stage label holds 1 to 80 characters.
const FUNNEL_LABEL = 80;

// INVARIANT: a FrontX series_tones or series_colors name holds 1 to 64 characters, and one other name fails the cell.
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
const numeric = (read: string, percent = false, round?: Rounding) => {
  const value = `double(${read})`;
  return `(${read} == null ? dyn(null) : dyn(${round ? round(value) : value}${percent ? " / 100.0" : ""}))`;
};

const number = (row: string, at: string, percent = false, round?: Rounding) =>
  numeric(`${row}[${at}]`, percent, round);

type ValueFormat = NonNullable<WidgetInstance["value_format"]>;

type FormatOf = (...columns: string[]) => ValueFormat | undefined;

const PERCENT = { value_type: "percent" } as const;

const SINCE_PREVIOUS = "since the previous period";

function statCaption(
  label: string | undefined,
  period: Grain | undefined
): string | undefined {
  if (!period) return label;
  return label ? `${label}, last full ${period}` : `Last full ${period}`;
}

const isPercent = (format: ValueFormat | undefined) =>
  format?.value_type === "percent";

const isDuration = (format: ValueFormat | undefined) =>
  format?.value_type === "duration";

const isCurrency = (format: ValueFormat | undefined) =>
  format?.value_type === "currency";

// INVARIANT: a duration and a currency show the exact value, as rounding loses a part of a duration or a cent of an amount.
const exact = (format: ValueFormat | undefined) =>
  isDuration(format) || isCurrency(format);

const formatted = (format: ValueFormat | undefined) =>
  format ? { value_format: format } : {};

const tickSteps = (format: ValueFormat | undefined) =>
  isDuration(format) ? { tick_steps: "duration" } : {};

const BARS = { max_bar_width: BAR_MAX_PX };

const EVERY_X_LABEL = {
  type: "category",
  tick_labels: "every",
  tick_angle: "auto",
} as const;

const xAxisOf = (x: string) =>
  x === BUCKET ? { ...EVERY_X_LABEL, tick_angle: 0 } : EVERY_X_LABEL;

// INVARIANT: FrontX fixes a cell's format when it builds the board, so the format comes from the listed widget, not the run.
function formatOf({
  percents = [],
  units = {},
  currencies = {},
}: DashboardWidget): FormatOf {
  return (...columns) => {
    if (columns.every((name) => percents.includes(name))) return PERCENT;

    const currency = own(currencies, columns[0]);
    if (currency && columns.every((name) => own(currencies, name) === currency))
      return { value_type: "currency", currency };

    const unit = own(units, columns[0]);
    if (!unit || columns.some((name) => own(units, name) !== unit))
      return undefined;
    // INVARIANT: a duration of any unit shows its two largest parts and never days, as the built-in metrics count hours. durationText in duration.ts writes the same text.
    return {
      value_type: "duration",
      unit,
      compound: true,
      compound_max: HOURS_UNIT,
    };
  };
}

type NameOf = (column: string) => string;

const nameOf =
  ({ labels }: DashboardWidget): NameOf =>
  (column) =>
    columnName(column, labels);

const DATE = cel(String.raw`^\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])`);

const MONTHS = cel(
  "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split(" ")
);

const FULL_MONTHS = cel(
  "January February March April May June July August September October November December".split(
    " "
  )
);

const GRAIN_TITLES: Record<Grain, string> = {
  hour: "Hour",
  day: "Day",
  week: "Week",
  month: "Month",
};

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

// INVARIANT: the service labels a bucket that starts before the range with the day the range starts, so only the first date of three or more can fall on another day.
const monthly = `cel.bind(ds, ${datedX}, size(ds) > 1 && ds.all(d, d.substring(8, 10) == '01' || (size(ds) > 2 && d == ds[0])))`;

const clocked = (date: string) => `size(${date}) >= 16`;

const hourly = "(has(response.grain) && response.grain == 'hour')";

const oneDay = `cel.bind(ds, ${datedX}, ds.all(d, d.substring(0, 10) == ds[0].substring(0, 10)))`;

// INVARIANT: `w` tells whether the x dates span more than one year, `m` whether two or more fall each on a first of the month, the first of three or more excepted, `h` whether the run buckets by hour, and `o` whether all fall on one day.
const dated = (body: string) =>
  `cel.bind(w, ${spansYears}, cel.bind(m, ${monthly}, cel.bind(h, ${hourly}, cel.bind(o, ${oneDay}, ${body}))))`;

// WORKAROUND: a FrontX category axis writes a date as it arrives, and the current chart writes `Nov 3`. A monthly bucket shows as `Nov 2026`.
const shortDate = (value: string) => {
  const month = `${MONTHS}[int(${value}.substring(5, 7)) - 1] + ' '`;
  const year = `${value}.substring(0, 4)`;
  const day = `string(int(${value}.substring(8, 10))) + (w ? ', ' + ${year} : '')`;
  const time = `${value}.substring(11, 16)`;
  const hour = `(o ? ${time} : ${month} + ${day} + ' ' + ${time})`;
  return `(${isDate(value)} ? dyn(h && ${clocked(value)} ? ${hour} : ${month} + (m ? ${year} : ${day})) : ${value})`;
};

// INVARIANT: the service starts a week on Monday, so a week ends on the Sunday on or after its label.
const bucketSpan = (value: string) => {
  const start = `timestamp(${value}.substring(0, 10) + 'T00:00:00Z')`;
  const end = `s + duration(string((7 - s.getDayOfWeek()) % 7 * 24) + 'h')`;
  const endMonth = `(e.getMonth() == s.getMonth() ? '' : ${MONTHS}[e.getMonth()] + ' ')`;
  const week = `cel.bind(s, ${start}, cel.bind(e, ${end}, ${MONTHS}[s.getMonth()] + ' ' + string(s.getDate()) + ' – ' + ${endMonth} + string(e.getDate()) + (w ? ', ' + string(e.getFullYear()) : '')))`;
  const month = `cel.bind(s, ${start}, ${FULL_MONTHS}[s.getMonth()] + ' ' + string(s.getFullYear()))`;
  return `(response.grain == 'week' ? ${week} : ${month})`;
};

const spansBucket = (value: string) =>
  `(${isDate(value)} && has(response.grain) && response.grain in ['week', 'month'])`;

// INVARIANT: the title comes with the data. FrontX reads a render only when it loads the board, and the grain follows the range.
const grainTitled = (series: string) =>
  `cel.bind(sr, ${series}, cel.bind(gt, ${cel(GRAIN_TITLES)}, has(response.grain) && response.grain in gt ? dyn({'x_axis_label': gt[response.grain], 'series': sr}) : dyn({'series': sr})))`;

// INVARIANT: the instance segment comes from the place only, so FrontX keeps the drawing of a cell whose chart type changes.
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
  name: NameOf,
  format: ValueFormat | undefined,
  render: Record<string, unknown>,
  series: (point: PointOf, value: string) => string
): Drawn {
  const point: PointOf = (row, xAt, yAt) => {
    const at = `${row}[${xAt}]`;
    const shown = `'x': ${shortDate(at)}, 'y': ${number(row, yAt, isPercent(format))}`;
    if (x !== BUCKET) return `{${shown}}`;
    return `(${spansBucket(at)} ? dyn({${shown}, 'x_label': ${bucketSpan(at)}}) : dyn({${shown}}))`;
  };
  const data = (series: string) =>
    x === BUCKET ? grainTitled(series) : `{'series': ${series}}`;

  return {
    ...formatted(format),
    type: "cartesian_chart",
    render: {
      x_axis: { ...xAxisOf(x), label: name(x) },
      y_axis: { type: "value", label: name(y), ...tickSteps(format) },
      ...render,
    },
    transform: `cel.bind(x, ${column(x)}, ${dated(`cel.bind(y, ${column(y)}, ${data(series(point, cel(name(y))))})`)})`,
  };
}

type Render = Record<string, unknown> & {
  series_tones?: Record<string, string>;
  series_colors?: Record<string, string>;
};

// INVARIANT: FrontX dashes a line or an area only, so the period before is a dashed line also beside bars.
const previousSeries = (previous: string) => ({
  name: previous,
  type: "line",
  line_style: "dashed",
  point_labels: "never",
});

// INVARIANT: the host adds `previousRows` only to the answer of a compared chart whose previous run answered.
const previousPoints = (previous: string, point: PointOf) =>
  `(has(response.previousRows) ? [{'name': ${cel(previous)}, 'points': response.previousRows.map(c, ${point("c", "0", "1")})}] : [])`;

// INVARIANT: the service names each series of a line, bar or area, so the legend shows the names it checked for repeats.
const shownName = (
  names: SeriesNames | undefined,
  at: number,
  column: string,
  name: NameOf
) => names?.values[at] ?? name(column);

function oneSeries(
  widget: { x: string; y: string; compare?: boolean },
  names: SeriesNames | undefined,
  name: NameOf,
  kind: string,
  format: ValueFormat | undefined,
  render: Render = {}
): Drawn {
  const drawn = { name: shownName(names, 0, widget.y, name), type: kind };
  const previous = widget.compare === true ? names?.previous : undefined;
  // INVARIANT: the period before stays neutral, and FrontX draws a series colour over a series tone.
  const { series_colors: colors, ...rest } = render;
  const kept = Object.entries(colors ?? {}).filter(
    ([series]) => series !== previous
  );

  return chart(
    widget.x,
    widget.y,
    name,
    format,
    {
      ...rest,
      ...(kept.length > 0 ? { series_colors: Object.fromEntries(kept) } : {}),
      ...(previous !== undefined
        ? {
            series: [drawn, previousSeries(previous)],
            series_tones: { ...render.series_tones, [previous]: "neutral" },
            legend_position: "bottom",
          }
        : { series: [drawn], legend_position: "none" }),
    },
    (point) => {
      const current = `[{'name': ${cel(drawn.name)}, 'points': response.rows.map(r, ${point("r", "x", "y")})}]`;
      return previous !== undefined
        ? `${current} + ${previousPoints(previous, point)}`
        : current;
    }
  );
}

// INVARIANT: the columns share one y axis, so the axis takes the title of no column, and the legend names each series.
function severalSeries(
  widget: { x: string; y: string[] },
  names: SeriesNames | undefined,
  name: NameOf,
  kind: string,
  format: ValueFormat | undefined,
  render: Render
): Drawn {
  const named = widget.y.map((read, at) => shownName(names, at, read, name));
  const line = (read: string, at: number, point: PointOf) =>
    `{'name': ${cel(named[at])}, 'points': response.rows.map(r, ${point("r", "x", column(read))})}`;

  return chart(
    widget.x,
    widget.y[0],
    name,
    format,
    {
      ...render,
      y_axis: { type: "value", ...tickSteps(format) },
      series: named.map((shown) => ({ name: shown, type: kind })),
      legend_position: "bottom",
    },
    (point) =>
      `[${widget.y.map((read, at) => line(read, at, point)).join(", ")}]`
  );
}

// INVARIANT: the transform binds `v` to one distinct value of the series column.
const seriesName = `(v == null || string(v) == '' ? ${cel(NO_NAME)} : string(v))`;

// INVARIANT: a blank series value draws as the dash, so its tone goes by the dash too.
function seriesColors(colors: Record<string, SeriesColor>): Render {
  const named = Object.entries(colors)
    .map(([name, color]) => [name === "" ? NO_NAME : name, color] as const)
    .filter(([name]) => [...name].length <= TONE_NAME);
  const tones = named.filter(([, color]) => !color.startsWith("#"));
  const hex = named.filter(([, color]) => color.startsWith("#"));

  return {
    ...(tones.length > 0 ? { series_tones: Object.fromEntries(tones) } : {}),
    ...(hex.length > 0 ? { series_colors: Object.fromEntries(hex) } : {}),
  };
}

function seriesPerValue(
  widget: Widget & { x: string; y: string; series: string },
  name: NameOf,
  format: ValueFormat | undefined,
  render: Record<string, unknown> = {}
): Drawn {
  const values = `response.distinct[${cel(widget.series)}]`;

  return chart(
    widget.x,
    widget.y,
    name,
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

// INVARIANT: FrontX and the service count characters by code point, and `length` counts UTF-16 units.
const shortened = (text: string, most: number) => {
  const points = Array.from(text);
  return points.length > most ? `${points.slice(0, most - 1).join("")}…` : text;
};

const clipped = (text: string, most: number) =>
  `(size(${text}) > ${most} ? ${text}.substring(0, ${most - 1}) + '…' : ${text})`;

// INVARIANT: FrontX refuses an empty or too long treemap name, so a blank name is the dash and a long one ends in an ellipsis.
function treemapName(value: string, most: number, blank: string): string {
  return `(${value} == null || string(${value}) == '' ? ${blank} : dyn(${clipped(`string(${value})`, most)}))`;
}

function heatmap(
  widget: Widget & { type: "heatmap" },
  name: NameOf,
  format: ValueFormat | undefined,
  daily: boolean
): Drawn {
  const labels = widget.labels !== false;
  const values = labels ? { show_cell_values: true } : {};
  const scale = isDuration(format) ? { color_scale: "quantile" } : {};
  const value = number(
    "r",
    "v",
    isPercent(format),
    exact(format) ? undefined : rounded
  );

  // INVARIANT: markPoint in mark-point.ts reads the rows each heatmap delivers. A matrix tile with no value has no row, and a calendar day with no value is a row with no button.
  if (widget.y !== undefined) {
    return {
      ...formatted(format),
      type: "heatmap",
      render: {
        ...values,
        ...scale,
        x_axis_label: name(widget.x),
        y_axis_label: name(widget.y),
      },
      transform: `cel.bind(x, ${column(widget.x)}, ${dated(`cel.bind(y, ${column(widget.y)}, cel.bind(v, ${column(widget.value)}, {'rows': response.rows.filter(r, r[v] != null).map(r, {'x': ${shortDate("r[x]")}, 'y': r[y], 'value': ${value}}), 'x_order': response.xOrder.map(o, ${shortDate("o")}), 'y_order': response.yOrder}))`)})`,
    };
  }
  if (!daily) {
    return oneSeries(
      { x: widget.x, y: widget.value },
      undefined,
      name,
      "bar",
      format,
      { ...BARS, value_labels: labels ? "always" : "auto" }
    );
  }

  return {
    ...formatted(format),
    type: "heatmap",
    render: {
      mode: "calendar",
      weekday_labels: "all",
      ...values,
      ...scale,
      empty_tile_drill_down: false,
    },
    transform: `cel.bind(x, ${column(widget.x)}, cel.bind(v, ${column(widget.value)}, cel.bind(days, response.rows.filter(r, ${isDate("r[x]")}), {'rows': days.exists(r, r[v] != null) ? days.map(r, {'x': r[x].substring(0, 10), 'value': ${value}}) : []})))`,
  };
}

function funnel(
  stages: readonly string[],
  name: NameOf,
  format: ValueFormat | undefined,
  labels: boolean
): Drawn {
  const stage = (read: string) =>
    `{'label': ${cel(shortened(name(read), FUNNEL_LABEL))}, 'value': size(response.rows) == 0 ? dyn(null) : cel.bind(v, ${column(read)}, ${number("response.rows[0]", "v", isPercent(format))})}`;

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
  name: NameOf,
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
      ? `[{'name': ${cel(name(widget.y))}, 'points': ${drawnRows}.map(r, ${point})}]`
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
            series: [{ name: name(widget.y), type: "scatter" }],
            legend_position: "none",
          }
        : {
            series_default: { type: "scatter" },
            legend_position: "bottom",
          }),
      // INVARIANT: the FrontX scatter tooltip names x by the x axis label, and "x" without one.
      x_axis: {
        type: "value",
        label: name(widget.x),
        // INVARIANT: FrontX writes x ticks in compact notation ("1K") only when x has a format.
        ...formatted(xFormat ?? { value_type: "number" }),
        ...tickSteps(xFormat),
      },
      y_axis: { type: "value", label: name(widget.y), ...tickSteps(format) },
      ...(widget.size === undefined ? {} : { size_label: name(widget.size) }),
    },
    transform,
  };
}

// INVARIANT: FrontX fails a progress cell below 0, so the bar stops at 0.
const share = (value: string, target: string) =>
  `cel.bind(n, double(${value}) / ${target}, dyn(n < 0.0 ? 0.0 : n))`;

function progress(value: string, of: string | number): string {
  if (typeof of === "number")
    return `(${value} == null ? dyn(null) : ${share(value, `double(${cel(of)})`)})`;

  const target = `r[${column(of)}]`;
  return `(${value} == null || ${target} == null || double(${target}) <= 0.0 ? dyn(null) : ${share(value, `double(${target})`)})`;
}

function table(widget: TableWidget, format: FormatOf, name: NameOf): Drawn {
  const columns: Record<string, unknown>[] = [];
  const cells: string[] = [];
  let trend = 0;
  const progressed = widget.columns.flatMap((entry) =>
    typeof entry !== "string" && entry.show === "progress" ? [entry.column] : []
  );
  const shared = (read: string) =>
    progressed.filter((column) => column === read).length > 1;

  for (const [index, entry] of widget.columns.entries()) {
    const key = `c${index}`;
    if (typeof entry === "string") {
      const shown = format(entry);
      const at = `r[${column(entry)}]`;
      columns.push({ key, title: name(entry), ...formatted(shown) });
      if (isPercent(shown))
        cells.push(number("r", column(entry), true, rounded));
      else if (isCurrency(shown)) cells.push(number("r", column(entry)));
      else cells.push(isDuration(shown) ? linked(at) : tableCell(at));
    } else if (entry.show === "sparkline") {
      columns.push({
        key,
        title: name(entry.column),
        kind: "sparkline",
        width: SPARKLINE_WIDTH,
        ...formatted(format(entry.column)),
      });
      cells.push(`r[size(response.columns) + ${trend}]`);
      trend += 1;
    } else {
      const target =
        typeof entry.of === "number" ? String(entry.of) : name(entry.of);
      columns.push({
        key,
        title: shared(entry.column)
          ? `${name(entry.column)} of ${target}`
          : name(entry.column),
        kind: "progress",
        above_one: "full",
        width: PROGRESS_WIDTH,
      });
      cells.push(progress(`r[${column(entry.column)}]`, entry.of));
    }
  }

  return {
    type: "grid",
    render: {
      columns,
      column_widths: "content",
      page_sizes: [TABLE_ROWS],
      search: true,
      ...(widget.row_numbers !== false ? { row_numbers: true } : {}),
    },
    transform: `{'rows': response.shownRows.map(r, [${cells.join(", ")}]), 'total_rows': size(response.rows)}`,
  };
}

function drawn(
  widget: Widget,
  names: SeriesNames | undefined,
  format: FormatOf,
  name: NameOf,
  daily: boolean,
  period?: Grain
): Drawn | Note {
  switch (widget.type) {
    case "table":
      return table(widget, format, name);
    case "line":
    case "area": {
      const shown = format(...valueColumns(widget.y));
      const lines = targetLines(widget.target, isPercent(shown));
      const labels = widget.labels !== false;
      const values = labels
        ? { point_labels: "always", ...(shown ? {} : ONE_DECIMAL_LABELS) }
        : {};
      // INVARIANT: lines can meet at one x, where no step parts their labels, so of several lines only a stacked area writes values.
      if (typeof widget.y !== "string") {
        return severalSeries(
          { x: widget.x, y: widget.y },
          names,
          name,
          widget.type,
          shown,
          lines
        );
      }
      if (!widget.series) {
        return oneSeries(
          { x: widget.x, y: widget.y, compare: widget.compare },
          names,
          name,
          widget.type,
          shown,
          { ...lines, ...values }
        );
      }
      const area = widget.type === "area";
      return seriesPerValue({ ...widget, series: widget.series }, name, shown, {
        ...lines,
        series_default: {
          type: widget.type,
          ...(area ? { stack_group: widget.series } : {}),
        },
        ...(area ? values : {}),
      });
    }
    case "bar": {
      const shown = format(...valueColumns(widget.y));
      const share = widget.series !== undefined && widget.stack === "percent";
      // INVARIANT: labels false writes values only where every bar has room for one, so a horizontal chart dense on its default range still writes them on a short range. A vertical bar under max_bar_width never has room.
      const values = widget.labels === false ? "auto" : "always";
      // WORKAROUND: a FrontX value label wraps at a space to its bar's width, so a two-part duration over a capped bar takes two lines.
      const width = widget.labels !== false && isDuration(shown) ? {} : BARS;
      const across = widget.horizontal
        ? {
            orientation: "horizontal",
            x_axis: {
              ...EVERY_X_LABEL,
              label: name(widget.x),
              tick_labels: "all",
            },
          }
        : {};
      const render: Render = {
        ...width,
        ...(shown ? {} : ONE_DECIMAL_LABELS),
        ...(widget.colors ? seriesColors(widget.colors) : {}),
        ...across,
        ...(share ? { stack_mode: "percent" } : {}),
        ...targetLines(widget.target, isPercent(shown) || share),
        value_labels: values,
      };
      if (typeof widget.y !== "string") {
        return severalSeries(
          { x: widget.x, y: widget.y },
          names,
          name,
          "bar",
          shown,
          render
        );
      }
      if (widget.series) {
        return seriesPerValue(
          { ...widget, series: widget.series },
          name,
          shown,
          {
            ...render,
            series_default: { stack_group: widget.series },
            stack_labels: "total",
          }
        );
      }
      return oneSeries(
        { x: widget.x, y: widget.y, compare: widget.compare },
        names,
        name,
        "bar",
        shown,
        render
      );
    }
    case "stat": {
      const shown = format(widget.value);
      const percent = isPercent(shown);
      const round = !exact(shown);
      const reference = widget.compare
        ? `, 'reference_value': ${previousFigure(widget.value, percent, round)}`
        : "";
      const rounding = round ? rounded : undefined;
      const card = (sparkline: string) =>
        `dyn({'value': ${number("response.rows[0]", "v", percent, rounding)}${reference}${sparkline}})`;
      const spark = `, 'sparkline': response.sparkline.map(p, ${numeric("p", percent, rounding)}), 'sparkline_labels': response.sparkline_labels`;
      const caption = statCaption(widget.label, period);
      return {
        type: "metric_card",
        ...formatted(shown),
        render: {
          ...(caption
            ? { value_label: caption, value_label_overflow: "truncate" }
            : {}),
          null_value: "dash",
          change_position: "headline",
          ...(widget.compare
            ? {
                better: widget.compare.better ?? "higher",
                reference_display: "badge",
                reference_label: period
                  ? `since the ${period} before`
                  : SINCE_PREVIOUS,
              }
            : {}),
        },
        transform: `size(response.rows) == 0 ? dyn({}) : dyn(cel.bind(v, ${column(widget.value)}, has(response.sparkline) ? ${card(spark)} : ${card("")}))`,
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
          ...(widget.labels !== false ? { legend_share: true } : {}),
        },
        transform: `cel.bind(l, ${column(widget.label)}, cel.bind(v, ${column(widget.value)}, {'slices': response.rows.map(r, {'label': (r[l] == null ? dyn(${cel(NO_NAME)}) : dyn(r[l])), 'value': ${number("r", "v", isPercent(shown))}})}))`,
      };
    }
    case "heatmap":
      return heatmap(widget, name, format(widget.value), daily);
    case "funnel":
      return funnel(
        widget.stages,
        name,
        format(...widget.stages),
        widget.labels !== false
      );
    case "treemap":
      return treemap(widget, format(widget.value));
    case "scatter":
      return scatter(widget, name, format(widget.y), format(widget.x));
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
  const description: unknown = widget.body.description;
  const instance = (role: string): WidgetInstance => ({
    id: dataWidgetId(shape.type, `${dashboard}/${key}/${role}`),
    title,
    ...(windowed && !widget.clock ? { description: "All time" } : {}),
    ...(typeof description === "string" && description
      ? { subtitle: shortened(description, WIDGET_DESCRIPTION_MAX) }
      : {}),
    render: shape.render,
    ...(shape.value_format ? { value_format: shape.value_format } : {}),
    empty_text: windowed && widget.clock ? EMPTY_WINDOW : NO_DATA,
    data: {
      request: runRequest(dashboard, widget, windowed),
      transform: shape.transform,
    },
  });

  if (widget.body.type === "stat") {
    return {
      size,
      height: "low",
      widget: { ...instance("cell"), title_overflow: "truncate" },
    };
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
  render: { body: string; tone?: "danger" },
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
        render: { ...render, text_width: "reading" },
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
  range?: string
): FrontxBoard {
  const byId = new Map(widgets.map((widget) => [widget.id, widget]));
  const windowed = (read.body.time_ranges ?? []).length > 0;
  // INVARIANT: a bucket series on a board with no window runs over all time, as runOptions asks.
  const period = bucketGrain(range ?? ALL_TIME);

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
      return [noteCell(id, key, { body: GONE, tone: "danger" })];
    }

    const shape = drawn(
      widget.body,
      widget.series_names,
      formatOf(widget),
      nameOf(widget),
      dailyBuckets(range, widget.grain),
      readsLastPeriod(widget) ? (widget.grain ?? period) : undefined
    );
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

    // INVARIANT: a widget whose drilldown has no records of its own takes no click on a mark.
    const cell = widgetCell(
      id,
      widget,
      widget.records === false ? shape : pickable(shape),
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
    layout: {
      cells,
      flexible: false,
      description_display: "badge",
      narrow_actions: "title_row",
      badge_width: "whole",
    },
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
export const scalar = (value: unknown) =>
  value === null || typeof value === "string" || typeof value === "number"
    ? value
    : String(value);

// INVARIANT: a FrontX grid sorts a cell by its value, so a date cell keeps the warehouse text, which sorts as its date.
const tableValue = (value: unknown) => {
  const text = formatTableDate(value);
  return text === null ? value : { text, value };
};

type Listed = Pick<DashboardWidget, "top" | "orders_by_measure">;

export function frontxAnswer(
  answer: MetricResult,
  widget: Widget,
  listed: Listed = {}
): FrontxAnswer {
  const { top } = listed;
  const scalars = answer.rows.map((row) => row.map(scalar));
  const result = {
    ...answer,
    rows: orderedRows(scalars, answer.columns, widget, listed),
  };
  const at = Object.fromEntries(
    result.columns.map((name, index) => [name, index])
  );
  const label = (value: unknown) => String(value ?? "—");
  const distinct = Object.fromEntries(
    result.columns.map((name, index) => [
      name,
      otherLast(
        [...new Set(result.rows.map((row) => row[index]))].sort((a, b) =>
          label(a).localeCompare(label(b), "en", { numeric: true })
        ),
        name === top?.column ? top.other : undefined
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
    ...heatmapOrder({ ...answer, rows: scalars }, widget, top),
  };
}

// INVARIANT: this is the DATE rule of the CEL transforms, so the rows sorted as dates are the rows a chart reads as dates.
const DATE_TEXT = /^\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])/;

const timeColumnOf = (widget: Widget) =>
  widget.type === "line" ||
  widget.type === "area" ||
  widget.type === "bar" ||
  widget.type === "heatmap"
    ? widget.x
    : undefined;

function datedAt(rows: unknown[][], at: number): boolean {
  const xs = rows.map((row) => row[at]).filter((x) => x != null);
  return (
    xs.length > 0 && xs.every((x) => typeof x === "string" && DATE_TEXT.test(x))
  );
}

export const earlier = (a: unknown, b: unknown) => {
  if (a == null || b == null) return Number(a == null) - Number(b == null);
  return String(a) < String(b) ? -1 : Number(String(a) > String(b));
};

const otherLast = <T>(values: T[], other: string | undefined) =>
  other === undefined
    ? values
    : [
        ...values.filter((value) => value !== other),
        ...values.filter((value) => value === other),
      ];

// INVARIANT: a bar over dates other than the bucket keeps the rank of a metric that a measure orders, such as its ten busiest days.
const keepsRank = (widget: Widget, { orders_by_measure }: Listed) =>
  widget.type === "bar" && widget.x !== BUCKET && orders_by_measure === true;

// INVARIANT: a chart draws its x in row order, and a metric's own order_by can sort its rows by value. So a time x goes in calendar order, and the folded group of a top otherwise goes last.
function orderedRows(
  rows: unknown[][],
  columns: string[],
  widget: Widget,
  listed: Listed
): unknown[][] {
  const time = timeColumnOf(widget);
  const xAt = time === undefined ? -1 : columns.indexOf(time);
  if (xAt >= 0 && datedAt(rows, xAt) && !keepsRank(widget, listed)) {
    return rows.toSorted((a, b) => earlier(a[xAt], b[xAt]));
  }

  const { top } = listed;
  const rankedAt = top ? columns.indexOf(top.column) : -1;
  if (top?.other === undefined || rankedAt < 0) return rows;

  const folded = (row: unknown[]) => row[rankedAt] === top.other;
  return [
    ...rows.filter((row) => !folded(row)),
    ...rows.filter((row) => folded(row)),
  ];
}

const distinctAt = (rows: unknown[][], at: number) =>
  at < 0 ? [] : [...new Set(rows.map((row) => row[at]))];

// INVARIANT: a heatmap lists every x and y of its rows, also one whose tiles hold no value, its dates in calendar order on both axes, and its other categories in row order. The warehouse returns the rows of a metric's top in the order of its rank, which it takes over all rows before its limit.
function heatmapOrder(
  result: MetricResult,
  widget: Widget,
  top: MetricTop | undefined
): Pick<FrontxAnswer, "xOrder" | "yOrder"> {
  if (widget.type !== "heatmap" || widget.y === undefined)
    return { xOrder: [], yOrder: [] };

  const axis = (column: string) => {
    const at = result.columns.indexOf(column);
    const values = distinctAt(result.rows, at);
    if (datedAt(result.rows, at)) return values.toSorted(earlier);
    return otherLast(values, column === top?.column ? top.other : undefined);
  };

  return { xOrder: axis(widget.x), yOrder: axis(widget.y) };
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
