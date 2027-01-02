import { Area, Bar, CartesianGrid, ComposedChart, LabelList, Line, ReferenceLine, Scatter, ScatterChart, Text, XAxis, YAxis, ZAxis, getNiceTickValues, usePlotArea, useXAxisScale, useYAxisScale, type LabelProps, type TextProps } from 'recharts';
import { ChartContainer, ChartTooltip, type ChartConfig } from '@gears-frontx/ui-kit';
import type { PickedMark, RenderWidgetPayload, ValueFormat } from '@gears-frontx/frontx-dashboard-root/contract';

import { compoundDurationUnitOf, formatShare, formatValue, textOf, nonFiniteProblemOf } from '../format';
import { legendOf, seriesColor } from './legend';
import { TONE_COLORS } from './palette';
import { dateFormatOf, timeOf as timeOfText } from '../time';
import { accessibleNameOf, DEFAULT_WIDGET_TEXTS, ValuesText, WidgetCannotBeShown, WidgetEmpty, type WidgetTexts } from '../states';
import type { CartesianData, CartesianRender, CartesianSeriesData, CartesianSeriesOption, ReferenceLineOption } from '../types';
import styles from '../widgets.module.css';
import { carriedMark, ChartShell, KeyboardPick } from './ChartShell';
import { PlotTooltipContent } from './tooltip';
import { charsIn, cutLabel, FILL, MIN_LABEL_CHARS, pickIndexOf, TICK, TICK_CHAR_WIDTH, TICK_TEXT_HEIGHT, tickTextWidth } from './chrome';
import type { ValuesTable } from './DataView';
import { isCompact, isLaidOut, useElementSize } from './size';
import { durationTicks, durationZeroTick } from './ticks';

// A bar gets its value written above it from this width up, in `auto` mode.
const MIN_LABELLED_BAR = 28;
const PRIMARY_AXIS_WIDTH = 44;
const SECONDARY_AXIS_WIDTH = 44;
// WORKAROUND: Recharts measures tick text at the page's font size, larger than the kit's tick size, and wraps it at the
// axis width: a rotated label breaks into overlapping lines and a two-part duration onto two. These ticks stay on one
// line, as does a category tick beside a horizontal chart, whose label is cut to its room instead.
const ONE_LINE_TICK = { ...TICK, width: 10_000 };
// INVARIANT: Recharts draws a y tick's text this far from the plot, so an axis is its longest tick text wide and this.
export const VALUE_TICK_GAP = 8;
// The heights of a value label and of an end label line, at the micro text size, with the value label's offset.
const VALUE_LABEL_HEIGHT = 12;
const END_LABEL_HEIGHT = 12;
const VALUE_LABEL_OFFSET = 4;
// The height of a value label's text above its baseline.
const VALUE_LABEL_ASCENT = 10;
// The least room between two value labels side by side, so neither touches the other.
const VALUE_LABEL_GAP = 4;
// The room an axis title takes beside its ticks: one micro text line with a gap.
const AXIS_TITLE = 16;
const DAY = 86_400_000;
// A sized scatter point's radius runs between these, its area in proportion to its size above the floor; a compact chart halves the largest.
const BUBBLE_RADIUS = { min: 3, max: 18, compactMax: 9 };
// The axis of a category value: a horizontal chart's categories stand on this y axis.
const CATEGORY_AXIS = 'category';

/**
 * A category tick: its label cut to the room the tick has, and, when cut, the full text in an SVG title, which the
 * browser shows on hover. Recharts measures the cut text, so it never drops a label for being long.
 */
function CategoryTick({ full, shown, ...props }: TextProps & { full: string; shown: string }) {
  return (
    <g>
      {shown === full ? null : <title>{full}</title>}
      <Text {...props}>{shown}</Text>
    </g>
  );
}

/**
 * A place on a time axis in epoch milliseconds: a number as it is, and a string by the widgets' one time reader (an
 * ISO 8601 date-time, or a bare `YYYY-MM-DD` date as its UTC midnight by the heatmap calendar's rule). NaN for any other
 * string, a day the calendar does not have such as 2026-02-30 (alone or before a time of day), and a time a date
 * cannot hold (Date takes only ±8.64e15 milliseconds around 1970).
 */
const timeOf = (x: string | number) => (typeof x === 'number' ? new Date(x).getTime() : (timeOfText(x) ?? NaN));
/** A point's place on its x axis: on a time axis an ISO x becomes epoch milliseconds, so it keys and draws as a number. */
const placeOf = (x: string | number | null, axis: 'category' | 'value' | 'time') => (axis === 'time' && typeof x === 'string' ? timeOf(x) : x);
/** The key of an x place: its kind and text, so "1" and 1 stay apart. */
const placeKey = (x: string | number | null) => `${typeof x}:${String(x)}`;

/**
 * The option a data series draws by: its own entry in `render.series`, else `series_default` under its name, else none
 * (bars on the primary axis).
 */
const optionsOf =
  (render: CartesianRender) =>
  (name: string | null): CartesianSeriesOption | undefined =>
    render.series?.find((option) => option.name === name) ??
    (render.series_default ? { ...render.series_default, name: name ?? '', type: render.series_default.type ?? 'bar' } : undefined);

/**
 * The order of the series the long form builds, which sets their colours, their stack order and their legend order:
 * the names with an entry of their own in `render.series` first, in the order of those entries, then the others in the
 * order they first appear in the points. The one place this order is decided; `seriesFormOf` is its one caller.
 */
function orderOfSeries(render: CartesianRender, firstSeen: (string | null)[]): (string | null)[] {
  const listed = (render.series ?? []).map((option) => option.name).filter((name, index, all) => firstSeen.includes(name) && all.indexOf(name) === index);
  return [...listed, ...firstSeen.filter((name) => name === null || !listed.includes(name))];
}

/** The data in the series form, with how a problem names a point and a series of it in the data as delivered. */
interface SeriesForm {
  data: CartesianSeriesData;
  pointAt: (series: number, point: number) => string;
  seriesAt: (series: number) => string;
}

/**
 * The delivered data in the series form, or the problem with its form: exactly one of `series` and `points`. The series
 * form is taken as delivered. The long form becomes one series per distinct `series` name, in the order
 * `orderOfSeries` gives, each with its points in delivered order; a problem then names a point by its index in `points`.
 */
function seriesFormOf(render: CartesianRender, data: CartesianData): SeriesForm | string {
  // @cpt-begin:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-form
  const hasSeries = data.series !== undefined;
  if (hasSeries === (data.points !== undefined)) return `cartesian_chart: the data has ${hasSeries ? 'both series and points' : 'neither series nor points'}, and takes exactly one of them`;
  // @cpt-end:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-form
  if (data.series !== undefined) return { data, pointAt: (series, point) => `series ${series} point ${point}`, seriesAt: (series) => `series ${series}` };
  const groups = new Map<string | null, { points: CartesianSeriesData['series'][number]['points']; from: number[] }>();
  (data.points ?? []).forEach(({ series, ...point }, index) => {
    const group = groups.get(series) ?? { points: [], from: [] };
    groups.set(series, group);
    group.points.push(point);
    group.from.push(index);
  });
  const built = orderOfSeries(render, [...groups.keys()]).map((name) => ({ name, ...groups.get(name)! }));
  return {
    data: { series: built.map(({ name, points }) => ({ name, points })) },
    pointAt: (series, point) => `point ${built[series].from[point]}`,
    seriesAt: (series) => `the series of point ${built[series].from[0]}`,
  };
}

// @cpt-algo:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2
/** The chart's own check of its data against its render, in either data form: the first problem found, or null. */
export function checkCartesian(render: CartesianRender, data: CartesianData): string | null {
  const form = seriesFormOf(render, data);
  return typeof form === 'string' ? form : checkSeriesForm(render, form);
}

function checkSeriesForm(render: CartesianRender, { data, pointAt, seriesAt }: SeriesForm): string | null {
  const axis = render.x_axis?.type ?? 'category';
  // The problem names the series and the point by position: series names are delivered data, which the console never gets.
  for (const [seriesIndex, series] of data.series.entries()) {
    for (const [index, point] of series.points.entries()) {
      if (point.x === null) continue;
      // @cpt-begin:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-value-x
      if (axis === 'value' && typeof point.x !== 'number') return `cartesian_chart: ${pointAt(seriesIndex, index)} needs a number x`;
      // @cpt-end:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-value-x
      // @cpt-begin:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-time-x
      // A number must also be a time a date can hold.
      if (axis === 'time' && !Number.isFinite(timeOf(point.x))) {
        return `cartesian_chart: ${pointAt(seriesIndex, index)} needs an ISO 8601 date-time, a YYYY-MM-DD date or epoch milliseconds`;
      }
      // @cpt-end:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-time-x
    }
  }
  // @cpt-begin:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-log-y
  for (const [seriesIndex, series] of data.series.entries()) {
    const secondary = optionsOf(render)(series.name)?.y_axis === 'secondary';
    if ((secondary ? render.y_axis_secondary?.type : render.y_axis?.type) !== 'log') continue;
    // On a value or time axis a point with a null x is not drawn, so its y is not checked.
    const index = series.points.findIndex((point) => (axis === 'category' || point.x !== null) && point.y !== null && !(point.y > 0));
    if (index >= 0) return `cartesian_chart: ${pointAt(seriesIndex, index)} needs a y above zero on its log axis`;
  }
  // @cpt-end:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-log-y
  // @cpt-begin:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-orientation
  if (render.orientation === 'horizontal' && axis !== 'category') return `cartesian_chart: orientation horizontal needs a category x axis, and the x axis is ${axis}`;
  // @cpt-end:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-orientation
  const optionOf = optionsOf(render);
  // @cpt-begin:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-extremes
  for (const [index, option] of (render.series ?? []).entries())
    if (option.mark_extremes !== undefined && option.type !== 'line' && option.type !== 'area')
      // An option without a type draws as bars, and is named so.
      return `cartesian_chart: series option ${index} is a ${option.type ?? 'bar'}, and mark_extremes applies to a line or area`;
  // @cpt-end:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-extremes
  // @cpt-begin:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-size
  for (const [seriesIndex, series] of data.series.entries()) {
    if ((optionOf(series.name)?.type ?? 'bar') === 'scatter') continue;
    for (const field of ['size', 'label'] as const) {
      const index = series.points.findIndex((point) => point[field] !== undefined && point[field] !== null);
      if (index >= 0) return `cartesian_chart: ${pointAt(seriesIndex, index)} has a ${field}, and only a scatter series takes one`;
    }
  }
  // @cpt-end:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-size
  const sideOf = (name: string | null) => (optionOf(name)?.y_axis === 'secondary' ? 'secondary' : 'primary');
  const stacked = (name: string | null) => optionOf(name)?.stack_group !== undefined && (optionOf(name)?.type ?? 'bar') !== 'scatter';
  // Under a percent stack an axis that carries a stack group shows shares.
  const percentSides = new Set(render.stack_mode === 'percent' ? data.series.filter((series) => stacked(series.name)).map((series) => sideOf(series.name)) : []);
  // @cpt-begin:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-percent
  if (render.stack_mode === 'percent') {
    // Every series drawn on a percent axis must be one of a group.
    for (const [seriesIndex, series] of data.series.entries()) {
      if (!percentSides.has(sideOf(series.name))) continue;
      if (!stacked(series.name)) return `cartesian_chart: ${seriesAt(seriesIndex)} is on a percent stacked axis without a stack group`;
      const index = series.points.findIndex((point) => point.y !== null && point.y < 0);
      if (index >= 0) return `cartesian_chart: ${pointAt(seriesIndex, index)} is negative, and a percent stack takes no negative value`;
    }
  }
  // @cpt-end:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-percent
  // @cpt-begin:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-reference
  const secondaryUsed = data.series.some((series) => optionOf(series.name)?.y_axis === 'secondary');
  for (const [index, line] of (render.reference_lines ?? []).entries()) {
    const on = line.axis ?? 'y';
    if (on === 'y_secondary' && !secondaryUsed) return `cartesian_chart: reference line ${index} is on y_secondary, and no series uses the secondary axis`;
    // On a time x axis a line takes what a point's x takes, within the same bound.
    if (on === 'x' && axis === 'time') {
      if (!Number.isFinite(timeOf(line.value))) return `cartesian_chart: reference line ${index} needs an ISO 8601 date-time, a YYYY-MM-DD date or epoch milliseconds on the time x axis`;
      continue;
    }
    if (typeof line.value === 'string' && (on !== 'x' || axis !== 'category')) return `cartesian_chart: reference line ${index} has a category value, and its axis is not a category x axis`;
    if (typeof line.value === 'number' && on === 'x' && axis === 'category') return `cartesian_chart: reference line ${index} has a number value on a category x axis, which takes a category`;
    if (on === 'x' || typeof line.value !== 'number') continue;
    // A value axis line follows the rules of the points on that axis: a share on a percent axis, above zero on a log one.
    const side = on === 'y_secondary' ? 'secondary' : 'primary';
    if (percentSides.has(side)) {
      if (line.value < 0 || line.value > 1) return `cartesian_chart: reference line ${index} is off its axis: on a percent axis a value is a share from 0 to 1`;
    } else if ((side === 'secondary' ? render.y_axis_secondary?.type : render.y_axis?.type) === 'log' && !(line.value > 0)) {
      return `cartesian_chart: reference line ${index} needs a value above zero on its log axis`;
    }
  }
  // @cpt-end:cpt-frontx-dashboard-algo-widget-catalog-cartesian-checks:p2:inst-wc-cart-reference
  return null;
}

/**
 * A bar value label at the end label's row: the y axis it is drawn on, the value at the bar's end, and whether
 * Recharts writes it below that end, which it does for a bar or stack segment that grows downwards.
 */
export interface LabelledTop {
  axis: 'primary' | 'secondary';
  value: number;
  below: boolean;
}

// The name of a series at its end, drawn on its last point so it follows a target that changes over the period.
// It moves up above any value label it would cover there. One component type for every render; LabelList clones the element with the point's props.
function EndLabel(props: LabelProps & { text?: string; last?: number; tops?: LabelledTop[]; horizontal?: boolean }) {
  const scales = { primary: useYAxisScale('primary'), secondary: useYAxisScale('secondary') };
  if (props.index !== props.last) return null;
  // A horizontal chart ends a series at its lowest category: the name stands to the right of that point.
  if (props.horizontal)
    return (
      <text x={Number(props.x) + 8} y={Number(props.y) + 4} textAnchor="start" className={styles.lineLabel}>
        {props.text}
      </text>
    );
  // Value label boxes as [top, bottom] pixel ranges, lowest on screen first, so each lift is checked against every box above it.
  const boxes = (props.tops ?? [])
    .map(({ axis, value, below }) => ({ y: scales[axis]?.(value), below }))
    .filter((box): box is { y: number; below: boolean } => typeof box.y === 'number' && Number.isFinite(box.y))
    .map(({ y, below }): readonly [number, number] => (below ? [y + VALUE_LABEL_OFFSET, y + VALUE_LABEL_OFFSET + VALUE_LABEL_HEIGHT] : [y - VALUE_LABEL_OFFSET - VALUE_LABEL_HEIGHT, y - VALUE_LABEL_OFFSET]))
    .sort((a, b) => b[0] - a[0]);
  let baseline = Number(props.y) - 8;
  for (const [top, bottom] of boxes) if (baseline > top && baseline - END_LABEL_HEIGHT < bottom) baseline = top - 2;
  return (
    <text x={Number(props.x)} y={baseline} textAnchor="end" className={styles.lineLabel}>
      {props.text}
    </text>
  );
}

/** The rows of a series' lowest and highest delivered values, on ties the first in axis order (the drawn order); a kind not asked for is absent. */
export interface ExtremeRows {
  min?: number;
  max?: number;
}

// About the width of one micro text character, for the room an extreme or reference label takes.
const LABEL_CHAR_WIDTH = 6;

/**
 * The mark of a series' lowest or highest point: a dot in the series colour with the value beside it, above a
 * highest point and below a lowest one (right and left of them on a horizontal chart). A label that would leave
 * the plot moves to the point's other side. One component type for every render; LabelList clones it per point.
 */
function ExtremeMark(props: LabelProps & { marks?: ExtremeRows; text?: (row: number) => string; color?: string; horizontal?: boolean; labelled?: boolean }) {
  const plot = usePlotArea();
  const row = Number(props.index);
  const kind = row === props.marks?.max ? 'max' : row === props.marks?.min ? 'min' : null;
  const x = Number(props.x);
  const y = Number(props.y);
  if (kind === null || !Number.isFinite(x) || !Number.isFinite(y)) return null;
  const text = props.text?.(row) ?? '';
  let label = null;
  if (props.labelled !== false) {
    if (props.horizontal) {
      const width = text.length * LABEL_CHAR_WIDTH;
      const right = plot ? plot.x + plot.width : Infinity;
      const left = plot ? plot.x : -Infinity;
      const after = kind === 'max' ? x + 7 + width <= right : !(x - 7 - width >= left);
      label = (
        <text x={after ? x + 7 : x - 7} y={y + 4} textAnchor={after ? 'start' : 'end'} className={styles.extremeLabel} data-extreme={kind}>
          {text}
        </text>
      );
    } else {
      const top = plot ? plot.y : -Infinity;
      const bottom = plot ? plot.y + plot.height : Infinity;
      // Above: the text's baseline 6px over the point, its top about 12px higher. Below: its top 6px under the point.
      const above = kind === 'max' ? y - 6 - VALUE_LABEL_HEIGHT >= top : y + 6 + VALUE_LABEL_HEIGHT > bottom;
      label = (
        <text x={x} y={above ? y - 6 : y + 6 + 10} textAnchor="middle" className={styles.extremeLabel} data-extreme={kind}>
          {text}
        </text>
      );
    }
  }
  return (
    <g data-extreme-mark={kind}>
      <circle cx={x} cy={y} r={3.5} fill={props.color} stroke="var(--background)" strokeWidth={1.5} />
      {label}
    </g>
  );
}

/** A drawn point of a line or area, in pixels. */
interface DrawnPoint {
  x: number;
  y: number;
}

/**
 * The line that a point label keeps clear of, row by row: the y axis it is drawn on, each row's x, and the value it is
 * drawn at. On a category axis, `steps` is the number of category steps across the plot.
 */
interface LabelLine {
  axis: 'primary' | 'secondary';
  xs: readonly (string | number | null)[];
  values: readonly (number | undefined)[];
  steps?: number;
}

/**
 * The highest and the lowest y of a line between the x values left and right, with its points joined by straight
 * segments and the point at y included. A missing point is a gap in the line.
 */
function spanOf(line: readonly (DrawnPoint | undefined)[], left: number, right: number, y: number) {
  let top = y;
  let bottom = y;
  for (let at = 1; at < line.length; at += 1) {
    const from = line[at - 1];
    const to = line[at];
    // INVARIANT: the rows are in axis order, so a segment runs from left to right.
    if (!from || !to || to.x < left || from.x > right) continue;
    for (const edge of [Math.max(left, from.x), Math.min(right, to.x)]) {
      const edgeY = to.x === from.x ? to.y : from.y + ((edge - from.x) / (to.x - from.x)) * (to.y - from.y);
      top = Math.min(top, edgeY);
      bottom = Math.max(bottom, edgeY);
    }
  }
  return { top, bottom };
}

/** A point label's halo in the card colour: a line or grid line that crosses the label stops at its text. */
const LABEL_HALO = { stroke: 'var(--card)', strokeWidth: 3, strokeLinejoin: 'round', paintOrder: 'stroke' } as const;

// A value by a line or area point, on the side its own line leaves free: above a peak, below a trough, and at a rise or
// fall on the side where the line climbs less under the label. It moves at most one label height off its point, or it
// reads as another point's; there the halo keeps it readable. A label below stays inside the plot, and a label at an
// edge of the plot ends at that edge. One component type for every render; LabelList clones it with the point's props.
function PointLabel(props: LabelProps & { text?: (value: number) => string; line?: LabelLine }) {
  const plot = usePlotArea();
  const xScale = useXAxisScale();
  const yScale = useYAxisScale(props.line?.axis);
  if (typeof props.value !== 'number' || !props.text) return null;
  const text = props.text(props.value);
  const x = Number(props.x);
  const y = Number(props.y);
  const width = text.length * LABEL_CHAR_WIDTH;
  const anchor = plot && x - width / 2 < plot.x ? 'start' : plot && x + width / 2 > plot.x + plot.width ? 'end' : 'middle';
  const left = anchor === 'start' ? x - VALUE_LABEL_GAP : anchor === 'end' ? x - width - VALUE_LABEL_GAP : x - width / 2 - VALUE_LABEL_GAP;
  const right = left + width + 2 * VALUE_LABEL_GAP;
  const row = Number(props.index);
  const line = props.line;
  const values = line?.values ?? [];
  // A category's rows stand evenly across the plot; a time or value axis places a row at its x.
  const xOf = (at: number) => (line?.steps ? x + ((at - row) * (plot?.width ?? NaN)) / line.steps : x + Number(xScale?.(line?.xs[at])) - Number(xScale?.(line?.xs[row])));
  // Only the rows from the last one left of the label to the first one right of it draw the line under the label.
  let first = row;
  while (first > 0 && xOf(first) >= left) first -= 1;
  let last = row;
  while (last < values.length - 1 && xOf(last) <= right) last += 1;
  const drawn = values.slice(first, last + 1).map((value, offset): DrawnPoint | undefined => {
    const point = { x: xOf(first + offset), y: Number(value === undefined ? NaN : yScale?.(value)) };
    return Number.isFinite(point.x) && Number.isFinite(point.y) ? point : undefined;
  });
  const { top, bottom } = spanOf(drawn, left, right, y);
  const rise = Math.min(y - top, VALUE_LABEL_HEIGHT);
  const fall = Math.min(bottom - y, VALUE_LABEL_HEIGHT);
  const below = bottom - y < y - top && (!plot || y + fall + VALUE_LABEL_OFFSET + VALUE_LABEL_HEIGHT <= plot.y + plot.height);
  return (
    <text x={x} y={below ? y + fall + VALUE_LABEL_OFFSET + VALUE_LABEL_ASCENT : y - rise - VALUE_LABEL_OFFSET} textAnchor={anchor} className={styles.valueLabel} {...LABEL_HALO}>
      {text}
    </text>
  );
}

/**
 * The reference lines of a render, each across the plot at its value, in the muted tone of the axes. A line
 * outside the data extends its axis to hold it. Its label stands at its end: the right end of a line across,
 * the top of an upright one.
 */
function referenceLinesOf(lines: ReferenceLineOption[] | undefined, horizontal: boolean, xAxis: 'category' | 'value' | 'time') {
  return (lines ?? []).map((line, index) => {
    const on = line.axis ?? 'y';
    // On a time x axis an ISO date-time stands at its epoch milliseconds, where a point with that x is drawn.
    const value = on === 'x' && xAxis === 'time' ? timeOf(line.value) : line.value;
    const valueAxis = on === 'y_secondary' ? 'secondary' : 'primary';
    const at = horizontal
      ? on === 'x'
        ? { y: value, yAxisId: CATEGORY_AXIS, xAxisId: 'primary' }
        : { x: value, xAxisId: valueAxis, yAxisId: CATEGORY_AXIS }
      : on === 'x'
        ? { x: value, yAxisId: 'primary' }
        : { y: value, yAxisId: valueAxis };
    const across = 'y' in at;
    return (
      <ReferenceLine
        key={`reference-${index}`}
        {...at}
        ifOverflow="extendDomain"
        stroke="var(--muted-foreground)"
        strokeWidth={1.5}
        strokeDasharray={(line.line_style ?? 'dashed') === 'dashed' ? '4 4' : undefined}
        className={styles.referenceLine}
        label={line.label ? { value: line.label, position: across ? 'insideBottomRight' : 'insideTopLeft', fill: 'var(--muted-foreground)', className: styles.referenceLabel } : undefined}
      />
    );
  });
}

/** The radii of sized scatter points as Recharts symbol areas: a point's area is its share of the largest size, above the floor. */
function bubbleAreaOf(maxSize: number, compact: boolean) {
  const largest = Math.PI * (compact ? BUBBLE_RADIUS.compactMax : BUBBLE_RADIUS.max) ** 2;
  const smallest = Math.PI * BUBBLE_RADIUS.min ** 2;
  return { largest, area: (size: number | null | undefined) => (typeof size === 'number' && maxSize > 0 ? Math.max(smallest, (size / maxSize) * largest) : smallest) };
}

type Row = Record<string, string | number | null>;

/**
 * A label counts when it says something: the package takes a text of nothing visible as none (as `accessibleNameOf`
 * does for a widget's name), so an empty or whitespace-only label adds no column, no tooltip header and no axis title.
 */
function saysSomething(label: unknown): label is string {
  return typeof label === 'string' && label.trim() !== '';
}

// One row per x position: in delivered order on a category axis, by value on a value or time axis,
// where a point with a null x has no position and is left out. The key keeps "1" and 1 apart, and a
// series that repeats an x gets one row per repeat, so no delivered point is overwritten. `v<i>` holds
// a series' delivered value, `s<i>` the value it is drawn at (see `drawnValues`), and `xLabel` the
// tooltip name of a category: the first `x_label` a point at that x carries.
function rowsOf(data: CartesianSeriesData, axis: 'category' | 'value' | 'time'): Row[] {
  const rows = new Map<string, Row>();
  data.series.forEach((series, index) => {
    const repeats = new Map<string, number>();
    for (const point of series.points) {
      if (axis !== 'category' && point.x === null) continue;
      const x = placeOf(point.x, axis);
      const value = placeKey(x);
      const repeat = repeats.get(value) ?? 0;
      repeats.set(value, repeat + 1);
      const key = `${value}#${repeat}`;
      const row = rows.get(key) ?? { x };
      if (axis === 'category' && saysSomething(point.x_label)) row.xLabel ??= point.x_label;
      row[`v${index}`] = point.y;
      row[`s${index}`] = point.y;
      rows.set(key, row);
    }
  });
  const list = [...rows.values()];
  return axis === 'category' ? list : list.sort((a, b) => Number(a.x ?? 0) - Number(b.x ?? 0));
}

/**
 * Sets the drawn values of the line and area series in sorted rows. On a value or time axis a row exists for
 * every x of every series, so a line or area that has no point at another series' x would break there:
 * it gets the value on the straight line between its own points around that x (straight on the axis's
 * scale: on a log axis, between the logarithms), which is drawn and never shown as a value. A null value
 * stays a gap. Line series of a stack group then draw the running total of the group's lines on their axis,
 * in delivered order; bars and areas stack among themselves in Recharts.
 */
function drawnValues(
  rows: Row[],
  data: CartesianSeriesData,
  axis: 'category' | 'value' | 'time',
  optionOf: (name: string | null) => CartesianSeriesOption | undefined,
  logAxis: (index: number) => boolean,
  percent = false,
) {
  const typeOf = (index: number) => optionOf(data.series[index].name)?.type ?? 'bar';
  if (axis !== 'category') {
    data.series.forEach((_, index) => {
      if (typeOf(index) !== 'line' && typeOf(index) !== 'area') return;
      const key = `v${index}`;
      let previous = -1;
      rows.forEach((row, at) => {
        if (!(key in row)) return;
        const from = rows[previous]?.[key];
        const to = row[key];
        if (previous >= 0 && typeof from === 'number' && typeof to === 'number') {
          // Halves of the x values, so two x values as far apart as 1.5e308 and -1.5e308 give a finite span.
          const x0 = Number(rows[previous].x) / 2;
          const halfSpan = Number(row.x) / 2 - x0;
          const log = logAxis(index) && from > 0 && to > 0;
          for (let between = previous + 1; between < at; between += 1) {
            const share = halfSpan === 0 ? 0 : (Number(rows[between].x) / 2 - x0) / halfSpan;
            // Between the logarithms, which stays finite for any two positive values; otherwise a weighted mean of the two
            // values, which stays between them where `to - from` would overflow.
            rows[between][`s${index}`] = log ? Math.exp((1 - share) * Math.log(from) + share * Math.log(to)) : from * (1 - share) + to * share;
          }
        }
        previous = at;
      });
    });
  }
  // A percent stack draws each member of a group at its share of the group's sum at that x, kept as `p<i>` for the
  // tooltip; bars and areas share a group, lines have their own, as they stack. A sum of 0 draws every member at 0. A
  // finite sum gives the exact share; only a sum beyond the largest number (two 1e308 values) is taken over the members
  // divided by the largest, so each still draws at half.
  if (percent) {
    const groups = new Map<string, number[]>();
    data.series.forEach((series, index) => {
      const option = optionOf(series.name);
      const type = typeOf(index);
      if (option?.stack_group === undefined || type === 'scatter') return;
      const group = `${option.y_axis === 'secondary' ? 'secondary' : 'primary'}:${option.stack_group}:${type === 'line' ? 'line' : 'fill'}`;
      groups.set(group, [...(groups.get(group) ?? []), index]);
    });
    for (const row of rows)
      for (const members of groups.values()) {
        const numberAt = (index: number) => (typeof row[`s${index}`] === 'number' ? (row[`s${index}`] as number) : 0);
        const plain = members.reduce((total, index) => total + numberAt(index), 0);
        // The scale the members are divided by before summing: 1 for a finite sum, the largest member otherwise.
        const scale = Number.isFinite(plain) ? 1 : members.reduce((most, index) => Math.max(most, numberAt(index)), 0);
        const sum = Number.isFinite(plain) ? plain : members.reduce((total, index) => total + numberAt(index) / scale, 0);
        for (const index of members) {
          const value = row[`s${index}`];
          if (typeof value !== 'number') continue;
          row[`s${index}`] = sum > 0 ? value / scale / sum : 0;
          row[`p${index}`] = row[`s${index}`];
        }
      }
  }
  const totals = new Map<string, number[]>();
  data.series.forEach((series, index) => {
    const option = optionOf(series.name);
    if (typeOf(index) !== 'line' || option?.stack_group === undefined) return;
    const group = `${option.y_axis === 'secondary' ? 'secondary' : 'primary'}:${option.stack_group}`;
    const sums = totals.get(group) ?? rows.map(() => 0);
    totals.set(group, sums);
    rows.forEach((row, at) => {
      const value = row[`s${index}`];
      if (typeof value !== 'number') return;
      sums[at] += value;
      // A running total beyond the largest number is not drawn: the line has a gap there.
      row[`s${index}`] = Number.isFinite(sums[at]) ? sums[at] : null;
    });
  });
}

/** The lowest and highest of the values a value axis draws its whole ticks over: a reference line on it extends them. */
function rangeOf(values: number[], referenceLines?: ReferenceLineOption[]): { low: number; high: number } | null {
  let low = Infinity;
  let high = -Infinity;
  const take = (value: unknown) => {
    if (typeof value !== 'number' || !Number.isFinite(value)) return;
    low = Math.min(low, value);
    high = Math.max(high, value);
  };
  values.forEach(take);
  for (const line of referenceLines ?? []) if ((line.axis ?? 'y') === 'y') take(line.value);
  return low > high ? null : { low, high };
}

/**
 * The tick count of a value axis with whole ticks: one per whole number from the floor of its lowest to the ceiling of
 * its highest value, from 2 to the Recharts default of 5. At 5 the whole ticks of a span below 4 step by 1 past its values
 * (0.2 and 0.6 would take 0 to 4); a wider span keeps the default. A compound duration in `ms` counts whole seconds
 * once its span reaches one (`msUnit`): its formatter writes anything from 1 s up in whole seconds, the coarsest part
 * it shows, so whole milliseconds step two ticks onto one label (0..2000 ms read 0ms 500ms 1s 2s 2s).
 */
function wholeTickCountOf(values: number[], referenceLines?: ReferenceLineOption[], msUnit = false): number {
  const range = rangeOf(values, referenceLines);
  if (!range) return 5;
  const scale = msUnit && range.high - range.low >= 1000 ? 1000 : 1;
  return Math.min(5, Math.max(2, Math.ceil(range.high / scale) - Math.floor(range.low / scale) + 1));
}

/** Whether a format draws whole ticks: no fraction digits (`decimals` like `max_decimals` 0, never a percent) or a compound duration, whose ticks name whole units. */
const wholeTicksOf = (format: ValueFormat | undefined, unit = compoundDurationUnitOf(format)) =>
  (format?.value_type !== 'percent' && (format?.decimals ?? format?.max_decimals) === 0) || unit !== null;

/**
 * The whole-second ticks of a compound duration in `ms` whose span reaches a second, at their milliseconds: the axis
 * takes them explicitly, since ranging the span itself by the whole-tick count can still step inside a second
 * (0..2400 ms would take 0, 800, 1600, 2400, whose labels read 0ms 1s 2s 2s). Ranging the span in seconds, the
 * coarsest part the formatter shows, keeps every tick on its own second. Null below a second, where the axis ranges
 * its whole milliseconds itself from the whole-tick count. A tick can stand past the span's ends (1200..2300 ms
 * takes 1 s and 3 s), so every axis that takes the ticks takes their extent as its domain: the ticks then cover the
 * values and none is drawn past the plot's edge. On the primary axis of a composed chart that is already so
 * (Recharts 3.10.1 takes a number axis's explicit ticks as its domain when no domain is set); the value x axis and
 * the scatter's axes are given the extent where the ticks are passed.
 */
function wholeSecondTicksOf(values: number[], referenceLines?: ReferenceLineOption[]): number[] | null {
  const range = rangeOf(values, referenceLines);
  if (!range || range.high - range.low < 1000) return null;
  const count = Math.min(5, Math.max(2, Math.ceil(range.high / 1000) - Math.floor(range.low / 1000) + 1));
  return getNiceTickValues([range.low / 1000, range.high / 1000], count, false).map((tick) => tick * 1000);
}

/** The sine of a tick angle: how much of a turned label's length runs along the axis it hangs under. */
const sineOf = (angle: number) => Math.abs(Math.sin((angle * Math.PI) / 180));

/**
 * The bar of a stack that carries its total label: the one that reaches the running total the stack's sum points to,
 * a positive sum its highest end and a negative one its lowest, and a sum of 0 the last bar, whose own end is the sum.
 */
function endBarOf(bars: { index: number; end: number }[], total: number): { index: number; end: number } {
  if (total > 0) return bars.reduce((best, bar) => (bar.end >= best.end ? bar : best));
  if (total < 0) return bars.reduce((best, bar) => (bar.end <= best.end ? bar : best));
  return bars[bars.length - 1];
}

// @cpt-dod:cpt-frontx-dashboard-dod-widget-catalog-rendering:p2
/** The `cartesian_chart` widget: the kit chart with Recharts series on one or two y axes. */
export function CartesianChart({
  payload,
  locale = 'en',
  texts = DEFAULT_WIDGET_TEXTS,
  label: labelProp,
  container,
  pick: sendPick,
}: {
  payload: RenderWidgetPayload<CartesianRender, CartesianData>;
  locale?: string;
  texts?: WidgetTexts;
  /** The chart's accessible name; `texts.chart` when the cell gives none. */
  label?: string;
  container?: HTMLElement | ShadowRoot | null;
  /** Sends a picked mark to the host; used only when `drill_down` is `host`. */
  pick?: (mark: PickedMark) => void;
}) {
  const { render, data: delivered, value_format } = payload;
  const pick = render.drill_down === 'host' ? sendPick : undefined;
  const label = accessibleNameOf(labelProp, payload.title, texts.chart);
  // A cap of no fraction digits (`decimals` 0 like `max_decimals` 0) draws whole ticks only on the primary value
  // axis, so no two labels round to one number.
  // A compound duration rounds every part to a whole unit, so a fractional tick would repeat a neighbour's label or
  // stand between whole units: its axis asks for whole ticks of its unit, which name a whole unit and read in the
  // two largest parts, as a wide span's ticks do (a 25000 s tick reads 6h 57m). In `ms` the coarsest part the
  // formatter shows is the second, so once the span reaches one the ticks are whole seconds
  // (`wholeSecondTicksOf`); below it they are whole milliseconds. Labels stay apart while the span is wide against
  // the smallest part shown; a narrow span far from zero can repeat (86400 to 86402 s all read 1d).
  const compoundUnit = compoundDurationUnitOf(value_format);
  // `decimals` fixes the fraction digits at least as hard as `max_decimals` caps them, so 0 of either promises whole values.
  const wholeTicks = wholeTicksOf(value_format, compoundUnit);
  const [measure, { width, height }] = useElementSize();
  const laidOut = isLaidOut({ width, height });
  const compact = isCompact(height);
  if (!delivered) return <WidgetCannotBeShown texts={texts} problem="cartesian_chart: no data" />;
  const nonFinite = nonFiniteProblemOf('cartesian_chart', payload);
  if (nonFinite) return <WidgetCannotBeShown texts={texts} problem={nonFinite} />;
  // The long form becomes named series here, before the checks; everything below draws the series form.
  const form = seriesFormOf(render, delivered);
  if (typeof form === 'string') return <WidgetCannotBeShown texts={texts} problem={form} />;
  const problem = checkSeriesForm(render, form);
  if (problem) return <WidgetCannotBeShown texts={texts} problem={problem} />;
  const { data } = form;
  if (data.series.length === 0 || data.series.every((series) => series.points.length === 0)) return <WidgetEmpty texts={texts} text={payload.empty_text} />;

  const axis = render.x_axis?.type ?? 'category';
  const optionOf = optionsOf(render);
  const typeOf = (name: string | null) => optionOf(name)?.type ?? 'bar';
  const tones = render.series_tones ?? {};
  const colors = render.series_colors ?? {};
  const colorOf = (name: string | null, index: number) => {
    // SAFETY: the colour lands in a style element, so only the `#RRGGBB` the schema allows is taken.
    if (name !== null && Object.hasOwn(colors, name) && /^#[0-9A-Fa-f]{6}$/.test(colors[name])) return colors[name];
    return name !== null && Object.hasOwn(tones, name) ? TONE_COLORS[tones[name]] : seriesColor(index);
  };
  const config: ChartConfig = Object.fromEntries(data.series.map((series, index) => [`s${index}`, { label: series.name ?? '', color: colorOf(series.name, index) }]));
  const format = (value: string | number | null) => (typeof value === 'number' ? formatValue(value, value_format, locale) : (value ?? ''));
  const unit = render.y_axis_secondary?.unit ?? '';
  // A series on the secondary axis shows plain numbers with that axis's unit; the others follow value_format.
  const onSecondary = (index: number) => optionOf(data.series[index]?.name ?? null)?.y_axis === 'secondary';
  const formatSeries = (index: number) => (value: string | number | null) =>
    onSecondary(index) && typeof value === 'number' ? `${formatValue(value, undefined, locale)}${unit}` : format(value);
  // A label on the plot rounds a plain number to label_decimals; the marks, the tooltip and the data view keep the delivered value.
  const plainFormat = value_format === undefined || (value_format.value_type === 'number' && value_format.decimals === undefined);
  const labelSeries = (index: number) => (value: number) => {
    const digits = render.label_decimals;
    if (digits === undefined || !(plainFormat || onSecondary(index))) return formatSeries(index)(value);
    const scale = 10 ** digits;
    return formatSeries(index)((Math.sign(value) * Math.round(Math.abs(value) * scale)) / scale);
  };
  // The tooltip names a series by its legend label and shows its value as the chart formats it.
  // A scatter entry is named by its axis: x by the x label, y by its series, which each point carries.
  const labelOf = (name: string, key: unknown, item: unknown) => {
    if (name === 'x') return xLabel;
    if (name === 'z') return sizeLabel;
    const series = (item as { payload?: { series?: unknown } } | undefined)?.payload?.series;
    if (name === 'y' && typeof series === 'number') return String(config[`s${series}`]?.label ?? '');
    return String(config[name]?.label ?? key);
  };
  const tooltipFormatter = (valueOf: (key: string, value: number, item: unknown) => string) =>
    function TooltipValue(value: unknown, key: unknown, item: unknown) {
      // A scatter entry names its axis by its dataKey ("x" or "y"); a series entry by its config key.
      const dataKey = (item as { dataKey?: unknown } | undefined)?.dataKey;
      const name = dataKey === 'x' || dataKey === 'y' || dataKey === 'z' ? String(dataKey) : String(key);
      return (
        <span className={styles.tooltipRow}>
          <span>{labelOf(name, key, item)}</span>
          <span className={styles.tooltipValue}>{typeof value === 'number' ? valueOf(name, value, item) : String(value ?? '')}</span>
        </span>
      );
    };
  // On a time axis, points that all fall on a midnight are days: every view shows the date alone, read in UTC when they
  // are UTC midnights, so a day delivered as 00:00Z keeps its date in any zone. Otherwise the ticks show the time of day
  // when the points span less than two days (with the day when they cross a local midnight) and dates beyond that,
  // and every other view shows the date with the time.
  const times = axis === 'time' ? data.series.flatMap((series) => series.points.map((point) => (typeof point.x === 'string' ? timeOf(point.x) : point.x))).filter((x): x is number => typeof x === 'number') : [];
  const first = times.reduce((min, time) => Math.min(min, time), Infinity);
  const last = times.reduce((max, time) => Math.max(max, time), -Infinity);
  const utcDays = times.every((time) => time % DAY === 0);
  const days = utcDays || times.every((time) => new Date(time).setHours(0, 0, 0, 0) === time);
  const timeStyle = times.some((time) => time % 60_000 !== 0) ? 'medium' : 'short';
  const oneDay = times.length > 0 && new Date(first).toDateString() === new Date(last).toDateString();
  const dayFormat: Intl.DateTimeFormatOptions = { dateStyle: 'medium', ...(utcDays ? { timeZone: 'UTC' } : {}) };
  const hours: Intl.DateTimeFormatOptions = { hour: 'numeric', minute: '2-digit', ...(timeStyle === 'medium' ? { second: '2-digit' } : {}) };
  // A date before the year 1 writes its era, so the year 0 (1 BC) does not read as the year 1.
  const tickDates = dateFormatOf(locale, days || last - first >= 2 * DAY ? dayFormat : oneDay ? { timeStyle } : { month: 'short', day: 'numeric', ...hours });
  const fullDates = dateFormatOf(locale, days ? dayFormat : { dateStyle: 'medium', timeStyle });
  const xFormat = axis === 'value' ? render.x_axis?.value_format : undefined;
  // A cap of no fraction digits, or a compound duration, draws whole ticks on the value x axis, as the widget's value
  // format draws them on the primary y axis: a fractional tick would round onto a neighbour's label. In `ms` the
  // whole ticks are whole seconds once the span reaches one, as on the primary y axis.
  const xCompoundUnit = compoundDurationUnitOf(xFormat);
  const xMsUnit = xCompoundUnit === 'ms';
  const xWholeTicks = axis === 'value' && wholeTicksOf(xFormat, xCompoundUnit);
  // `tick_steps: duration` ticks a duration axis at whole clock steps (`durationTicks`), and its zero tick reads a bare 0.
  const xDurationSteps = axis === 'value' && render.x_axis?.tick_steps === 'duration';
  const yDurationSteps = render.y_axis?.tick_steps === 'duration';
  // A reference line on the value x axis extends it to hold the line, so its value counts for the ticks like a point's x.
  const xLineValues = (render.reference_lines ?? []).flatMap((line) => ((line.axis ?? 'y') === 'x' && typeof line.value === 'number' ? [line.value] : []));
  const xText = (value: string | number | null) => (axis === 'time' && typeof value === 'number' ? fullDates(value) : textOf(value, xFormat, locale));
  const tickText = (value: string | number | null) => {
    if (typeof value !== 'number' || axis === 'category') return textOf(value, undefined, locale);
    // The x ticks of a value axis are plain numbers without a value format, and compact with one, as the y ticks are;
    // a whole-tick format writes them in standard notation, as the primary y axis writes its whole ticks.
    if (axis === 'time') return tickDates(value);
    return (xDurationSteps ? durationZeroTick(value, xFormat, locale) : null) ?? formatValue(value, xFormat, locale, xFormat && !xWholeTicks ? 'compact' : undefined);
  };
  const xAxisTitle = saysSomething(delivered.x_axis_label) ? delivered.x_axis_label : render.x_axis?.label;
  const xLabel = xAxisTitle ?? texts.columns.x;
  const sizeLabel = render.size_label ?? texts.columns.size;
  // Sized scatter points: the largest delivered size sets the largest bubble, so sizes of all series compare.
  const sizes = data.series.flatMap((series) => series.points.flatMap((point) => (typeof point.size === 'number' ? [point.size] : [])));
  const sized = sizes.length > 0;
  const labelled = data.series.some((series) => series.points.some((point) => saysSomething(point.label)));
  const bubbles = bubbleAreaOf(sizes.reduce((max, size) => Math.max(max, size), 0), compact);
  const formatSize = (value: string | number | null) => (typeof value === 'number' ? formatValue(value, undefined, locale) : (value ?? ''));
  // Axis titles: the x title under the ticks, a y title along its axis, outside the ticks; each axis grows by the title's line.
  // The offsets keep the whole line inside the chart: the descenders of an x title, half the line height of a turned y title.
  const titleOf = (value: string | undefined, side: 'x' | 'xTop' | 'primary' | 'secondary') =>
    value
      ? {
          value,
          fill: TICK.fill,
          className: styles.axisTitle,
          ...(side === 'x' || side === 'xTop'
            ? { position: side === 'x' ? ('insideBottom' as const) : ('insideTop' as const), offset: 3 }
            : { angle: side === 'primary' ? -90 : 90, position: side === 'primary' ? ('insideLeft' as const) : ('insideRight' as const), offset: 8, style: { textAnchor: 'middle' as const } }),
        }
      : undefined;
  const scatterOnly = axis !== 'category' && data.series.every((series) => typeOf(series.name) === 'scatter');
  const percent = render.stack_mode === 'percent';
  // An axis that carries a stack group shows shares under a percent stack (the check keeps every series there in a group).
  const percentAxis = (side: 'primary' | 'secondary') =>
    percent && data.series.some((series, index) => optionOf(series.name)?.stack_group !== undefined && typeOf(series.name) !== 'scatter' && (onSecondary(index) ? 'secondary' : 'primary') === side);
  // Whole ticks on the primary axis are whole numbers, so their labels are exact in standard notation; compact notation
  // rounds two of them to one number (1,500 and 2,000 both read 2K), which the whole-tick promise rules out. A percent
  // axis keeps its shares and a logarithmic axis the ticks of its own scale.
  const primaryWhole = () => wholeTicks && !percentAxis('primary') && render.y_axis?.type !== 'log';
  const valueTickText = (side: 'primary' | 'secondary') => (value: number) =>
    side === 'primary'
      ? ((yDurationSteps ? durationZeroTick(value, value_format, locale) : null) ?? formatValue(value, value_format, locale, primaryWhole() ? undefined : 'compact'))
      : `${formatValue(value, undefined, locale, 'compact')}${unit}`;
  const valueAxisWidth = (side: 'primary' | 'secondary') => {
    const options = side === 'primary' ? render.y_axis : render.y_axis_secondary;
    const title = options?.label ? AXIS_TITLE : 0;
    const base = side === 'primary' ? PRIMARY_AXIS_WIDTH : SECONDARY_AXIS_WIDTH;
    if (percentAxis(side)) return base + title;
    const values: number[] = [];
    const totals = new Map<string, number>();
    data.series.forEach((series, index) => {
      if ((onSecondary(index) ? 'secondary' : 'primary') !== side) return;
      const option = optionOf(series.name);
      const type = typeOf(series.name);
      const group = option?.stack_group !== undefined && type !== 'scatter' ? `${type === 'line' ? 'line' : 'fill'}:${option.stack_group}` : undefined;
      for (const point of series.points) {
        if (point.y === null || (axis !== 'category' && point.x === null)) continue;
        if (group === undefined) {
          values.push(point.y);
          continue;
        }
        // A stack draws one signed running total per x, as `primaryValues` collects for the whole ticks: a stack of
        // -1 and 2 draws over -1 to 1, so ranging its negative and positive parts apart (to -1 and 2) measures a
        // wider axis than the ticks it draws.
        const key = `${group}:${placeKey(placeOf(point.x, axis))}`;
        const total = (totals.get(key) ?? 0) + point.y;
        totals.set(key, total);
        values.push(total);
      }
    });
    for (const line of render.reference_lines ?? []) if ((line.axis ?? 'y') === (side === 'primary' ? 'y' : 'y_secondary') && typeof line.value === 'number') values.push(line.value);
    const drawn = values.filter(Number.isFinite);
    if (drawn.length === 0) return base + title;
    const log = options?.type === 'log';
    const fromZero = !scatterOnly && !log;
    const low = drawn.reduce((min, value) => Math.min(min, value), fromZero ? 0 : Infinity);
    const high = drawn.reduce((max, value) => Math.max(max, value), fromZero ? 0 : -Infinity);
    // The whole ticks the primary axis draws for max_decimals 0 or a compound duration, or the YAxis defaults of 5
    // and allowDecimals, so the width estimate is the width of the ticks the axis draws. The count comes from the
    // same values the axis counts them from (`primaryAxisValues`), not from the delivered values alone: the 0 a bar
    // or an area starts at widens the span the ticks cover, and the axis counts them over it. The explicit ticks of
    // the primary axis are computed once for the estimate and the axis (`primaryTicks`).
    const whole = wholeTicks && side === 'primary' && !log;
    const tickCount = whole ? wholeTickCountOf(primaryAxisValues, render.reference_lines, compoundUnit === 'ms') : 5;
    const explicitTicks = side === 'primary' ? primaryTicks : null;
    // INVARIANT: 5 and true are the YAxis defaults of tickCount and allowDecimals, so these are the ticks Recharts draws.
    const ticks = log ? [low, high] : (explicitTicks ?? getNiceTickValues([low, high], tickCount, !whole));
    // The widest tick by glyph, not the longest by characters: a percent sign is wider than a digit, a fraction's dot
    // narrower, so the same count of characters does not mean the same width of text.
    const widest = ticks.reduce((most, value) => Math.max(most, tickTextWidth(valueTickText(side)(value))), 0);
    return Math.max(base, Math.min(Math.ceil(widest) + VALUE_TICK_GAP, Math.round(width / 3))) + title;
  };
  const rows = rowsOf(data, axis);
  // The rows' drawn values before anything measures them: a line stack holds its running totals, and a line or area
  // on a value or time axis holds the values between its points, as the chart draws them.
  drawnValues(rows, data, axis, optionOf, (index) => (onSecondary(index) ? render.y_axis_secondary?.type : render.y_axis?.type) === 'log', percent);
  // The values the primary axis spans, for its whole ticks. A chart of scatter series only: the y of each point on that
  // axis, a point with a null x or y counting as no value (it is not drawn).
  const scatterPrimaryValues = () => data.series.flatMap((series, index) => (onSecondary(index) ? [] : series.points.map((point) => (point.x === null ? NaN : (point.y ?? NaN)))));
  // Any other chart: 0, where it starts, each drawn value of its series, and each running total of a bar or area stack
  // on it, which Recharts stacks in series order (a line stack already holds its totals).
  const primaryValues = (rows: Row[]) => {
    const values = [0];
    for (const row of rows) {
      const stacks = new Map<string, number>();
      data.series.forEach((series, index) => {
        const value = row[`s${index}`];
        if (onSecondary(index) || typeof value !== 'number') return;
        const group = optionOf(series.name)?.stack_group;
        const type = typeOf(series.name);
        const inStack = group !== undefined && type !== 'line' && type !== 'scatter';
        const total = inStack ? (stacks.get(group) ?? 0) + value : value;
        if (inStack) stacks.set(group, total);
        values.push(total);
      });
    }
    return values;
  };
  // What the axis and the width estimate both count the whole ticks over: the scatter's values, or the composed
  // chart's, so the estimate measures the ticks the axis draws.
  const primaryAxisValues = scatterOnly ? scatterPrimaryValues() : primaryValues(rows);
  // A compound duration in ms whose span reaches a second takes its whole-second ticks explicitly, on the primary
  // axis and in the texts the axis width is measured by: computed once here, so the estimate measures the ticks the
  // axis draws. A tick can stand past the data, so an axis that takes the ticks takes their extent as its domain
  // (the composed primary axis through the ticks themselves, the scatter's y axis where they are passed).
  const primarySecondTicks = compoundUnit === 'ms' && primaryWhole() ? wholeSecondTicksOf(primaryAxisValues, render.reference_lines) : null;
  // The whole clock steps of `tick_steps: duration` over the same values, which take the place of any other explicit
  // ticks; a percent or a logarithmic axis keeps its own.
  const primaryRange = rangeOf(primaryAxisValues, render.reference_lines);
  const primaryStepTicks = yDurationSteps && primaryRange && !percentAxis('primary') && render.y_axis?.type !== 'log' ? durationTicks(primaryRange.low, primaryRange.high, value_format) : null;
  const primaryTicks = primaryStepTicks ?? primarySecondTicks;
  const primaryWidth = valueAxisWidth('primary');
  const secondaryWidth = valueAxisWidth('secondary');
  const xTitle = xAxisTitle ? AXIS_TITLE : 0;
  // The x values the value x axis spans: each row's x place, and each reference line on the axis, which extends it.
  const xValues = axis === 'value' ? [...rows.flatMap((row) => (typeof row.x === 'number' ? [row.x] : [])), ...xLineValues] : [];
  // A compound duration in ms whose span reaches a second takes its whole-second ticks explicitly, on the value x
  // axis and in the texts the room under the plot is measured by. A tick can stand past the data, so the axis takes
  // the ticks' extent as its domain where they are passed, and no tick is drawn past the plot's edge.
  const xSecondTicks = xWholeTicks && xMsUnit ? wholeSecondTicksOf(xValues) : null;
  const xRange = rangeOf(xValues);
  const xTicks = (xDurationSteps && xRange ? durationTicks(xRange.low, xRange.high, xFormat) : null) ?? xSecondTicks;
  const secondary = data.series.some((_, index) => onSecondary(index));
  // The domain of a value x axis: the extent of the ticks it takes explicitly, so a tick past the data is still inside
  // the plot, and the data's own bounds without them.
  const xDomain = xTicks ? [xTicks[0], xTicks[xTicks.length - 1]] : ['dataMin', 'dataMax'];
  // The plot's width with no left margin: the chart less its value axes, or less the right margin without a secondary axis.
  const levelPlotWidth = width - primaryWidth - (secondary ? secondaryWidth : 8);
  // INVARIANT: With bars, Recharts gives each category a band and puts its tick in the middle of the band. Without bars, the first tick is on the plot's left edge.
  const bands = axis === 'category' && data.series.some((series) => typeOf(series.name) === 'bar') ? rows.length : 0;
  // The margin for an edge label that runs `run` px past its tick toward the edge, where `room` px outside the plot are
  // free. The label can use that room and half of the edge band. The margin makes each band narrower, so the margin
  // solves margin = run - room - (plot - margin) / (2 × bands), with plot the plot's width with no margin on that side.
  const marginOf = (run: number, room: number, plot: number) => Math.max(0, Math.ceil(bands > 0 ? (2 * bands * (run - room) - plot) / (2 * bands - 1) : run - room));
  // The left margin for a first label that runs `run` px left of its tick, which can use the y axis.
  const leftMarginOf = (run: number) => marginOf(run, primaryWidth, levelPlotWidth);
  // A rotated label runs left of its tick: the first one's label can pass the y axis, so the chart keeps that room and the plot is narrower by it.
  const overhangOf = (angle: 0 | -45 | -90, firstLabel: number) =>
    angle === 0 ? 0 : leftMarginOf(Math.ceil(firstLabel * TICK_CHAR_WIDTH * Math.cos((Math.abs(angle) * Math.PI) / 180)));
  // A turned label is cut to its cap: the characters that fit along a third of the chart's height under the plot, so
  // a long category name is cut rather than growing the axis. `autoAngle` judges the same cap, so the two share it.
  const turnedCharsOf = (angle: -45 | -90) => Math.max(MIN_LABEL_CHARS + 1, charsIn((height / 3 - 16 - xTitle) / sineOf(angle)));
  // `auto` keeps the angle that shows the most of each category label, level included: an angle at which every whole
  // label fits its band wins, and past that the chart compares, for 0, -45 and -90, the characters of the labels each
  // angle keeps over the bands it names - a level label by the room of its band, a turned one by its cap of a third
  // of the height - and takes the angle that keeps the most. On a tie the lower axis stays: 45° keeps the axis lower
  // than 90°, level lower yet.
  const autoAngle = (): 0 | -45 | -90 => {
    if (axis !== 'category' || rows.length === 0 || width === 0) return 0;
    const longest = rows.reduce((max, row) => Math.max(max, tickText(row.x ?? null).length), 0);
    if (longest * TICK_CHAR_WIDTH + 8 <= levelPlotWidth / rows.length) return 0;
    // A level label is cut to the room its band's slot holds once the thinned-out bands widen it; a turned one to its
    // cap. The first label runs past the y axis by its cut length, and the margin the chart keeps for it narrows
    // every band, which the slot counts.
    const kept = (angle: 0 | -45 | -90) => {
      const cap = angle === 0 ? Infinity : turnedCharsOf(angle);
      const slot = (levelPlotWidth - overhangOf(angle, Math.min(cap, tickText(rows[0].x ?? null).length))) / rows.length;
      const needed = angle === 0 ? Math.min(longest, MIN_LABEL_CHARS + 1) * TICK_CHAR_WIDTH + 8 : TICK_TEXT_HEIGHT / sineOf(angle);
      const step = slot > 0 ? Math.max(1, Math.ceil(needed / slot)) : 1;
      const chars = angle === 0 ? Math.min(charsIn(step * slot - 8), longest) : Math.min(cap, longest);
      return Math.ceil(rows.length / step) * chars;
    };
    let best: 0 | -45 | -90 = 0;
    for (const angle of [-45, -90] as const) if (kept(angle) > kept(best)) best = angle;
    return best;
  };
  const askedAngle = render.x_axis?.tick_angle ?? 0;
  // tick_angle turns the x ticks under the plot; a horizontal chart writes its categories level beside it.
  const angle = compact || render.orientation === 'horizontal' ? 0 : askedAngle === 'auto' ? autoAngle() : askedAngle;
  const legend = compact && data.series.length <= 1 ? 'none' : render.legend_position;
  const sine = sineOf(angle);
  // The x axis height for tick labels of up to `longest` characters at the tick angle, with the x title.
  const xAxisHeight = (longest: number) => (angle === 0 ? 30 : Math.ceil(longest * TICK_CHAR_WIDTH * sine) + 16) + xTitle;
  // A rotated label runs left of its tick: the first one's label can pass the y axis, so the chart keeps that room and the plot is narrower by it.
  const xTick = { angle, tick: angle === 0 ? TICK : ONE_LINE_TICK, textAnchor: angle === 0 ? ('middle' as const) : ('end' as const) };

  // Scatter series on a value or time x axis carry their own x and y per point, so the chart draws each series on two value axes.
  // On a category axis they draw as points over the categories of the composed chart below.
  if (scatterOnly) {
    // On a time axis an ISO x becomes epoch milliseconds, so every view of it shows the same localized date.
    const xOf = (x: string | number | null) => placeOf(x, axis);
    // A point label stands in its own column after the series; the x, y and size columns move one place right.
    const shift = labelled ? 1 : 0;
    const table: ValuesTable = {
      columns: [texts.columns.series, ...(labelled ? [texts.columns.label] : []), xLabel, render.y_axis?.label ?? texts.columns.y, ...(sized ? [sizeLabel] : [])],
      rows: data.series.flatMap((series) => series.points.map((point) => [series.name, ...(labelled ? [point.label ?? null] : []), xOf(point.x), point.y, ...(sized ? [point.size ?? null] : [])])),
    };
    // The series of each table row, so a y value is formatted by its own series' axis.
    const seriesOfRow = data.series.flatMap((series, index) => series.points.map(() => index));
    const formatCell = (row: number, column: number, value: string | number | null) =>
      column === 1 + shift ? xText(value) : column === 2 + shift ? formatSeries(seriesOfRow[row])(value) : column === 3 + shift ? formatSize(value) : format(value);
    const scatterSecondary = data.series.some((_, index) => onSecondary(index));
    const offsets = data.series.map((_, index) => data.series.slice(0, index).reduce((sum, series) => sum + series.points.length, 0));
    // A bubble at the edge of the data keeps its whole disc inside the plot: the axes leave the largest radius free at their ends.
    const edge = sized ? Math.ceil(Math.sqrt(bubbles.largest / Math.PI)) + 1 : 0;
    const bubblePadding = { x: { left: edge, right: edge }, y: { top: edge, bottom: edge } };
    // The x texts the room under and left of the plot is measured by. On a value axis the ticks are round values
    // around the data (1 to 9 draws 0 to 12), which the domain of auto extends to, so they are collected the way the
    // width estimate collects the y ticks; a time axis draws its own date ticks of the delivered times.
    const xTickTexts =
      axis === 'value' && xValues.length > 0
        ? (
            xTicks ??
            getNiceTickValues(
              [xValues.reduce((min, x) => Math.min(min, x), Infinity), xValues.reduce((max, x) => Math.max(max, x), -Infinity)],
              xWholeTicks ? wholeTickCountOf(xValues, undefined, xMsUnit) : 5,
              !xWholeTicks,
            )
          ).map((tick) => tickText(tick))
        : table.rows.map((row) => tickText(row[1 + shift]));
    const longestXText = xTickTexts.reduce((most, text) => Math.max(most, text.length), 0);
    // The first tick stands on the plot's left edge, so its rotated label is the one that can pass the y axis. On a
    // time axis the delivered rows stand in for the ticks, and they may arrive newest-first, so the label of the
    // smallest x is the one that runs left, not the first delivered one.
    // The rows with a numeric x: a point with a null x has no place, and Number(null) is 0, below any epoch after
    // 1970, so it would win the reduce and its empty text would measure no room for the leftmost label.
    const dated = table.rows.filter((row) => typeof row[1 + shift] === 'number');
    const firstLabelCharsOf = () => {
      if (axis === 'time' && dated.length > 0) return tickText(dated.reduce((left, row) => (Number(row[1 + shift]) < Number(left[1 + shift]) ? row : left))[1 + shift]).length;
      if (xTickTexts.length > 0) return xTickTexts[0].length;
      return 0;
    };
    const firstOverhang = overhangOf(angle, firstLabelCharsOf());
    // The domain of the scatter's x axis: on a value axis the data's own nice range holds it (`auto` extends the
    // domain to the round ticks the axis draws), on a time axis the data itself. The whole-second ticks the axis
    // takes explicitly are its domain instead, so a tick past the data is still inside the plot. Named apart from
    // the composed chart's `xDomain` above, which takes the data's own bounds on a value axis, so no shadowing and
    // no change of either domain.
    const scatterXDomainOf = () => {
      if (xTicks) return [xTicks[0], xTicks[xTicks.length - 1]];
      if (axis === 'value') return ['auto', 'auto'];
      return ['dataMin', 'dataMax'];
    };
    const scatterXDomain = scatterXDomainOf();
    return (
      <div ref={measure} className={styles.fill} role="figure" aria-label={label}>
        <ChartShell
          drillDown={render.drill_down === true}
          pick={pick}
          laidOut={laidOut}
          table={table}
          label={texts.dataOf(label)}
          texts={texts}
          format={(value, column, row) => formatCell(row, column, value)}
          locale={locale}
          container={container}
          draw={(onPick) => (
            <ChartContainer config={config} style={FILL}>
              <ScatterChart margin={{ top: 8, right: 8, bottom: 0, left: firstOverhang }}>
                {pick ? <KeyboardPick markOf={carriedMark} /> : null}
                <CartesianGrid />
                <XAxis type="number" dataKey="x" name={xLabel} domain={scatterXDomain} padding={bubblePadding.x} tickLine={false} axisLine={false} allowDecimals={!xWholeTicks} {...(xWholeTicks ? { tickCount: wholeTickCountOf(xValues, undefined, xMsUnit) } : {})} {...(xTicks ? { ticks: xTicks } : {})} tickFormatter={(value: number) => tickText(value)} height={xAxisHeight(longestXText)} label={titleOf(xAxisTitle, 'x')} {...xTick} />
                {/* A log axis keeps the ticks of its own scale, which can be fractional: exempt from the whole-tick promise, so no explicit ticks are built for it. */}
                <YAxis
                  yAxisId="primary"
                  tick={ONE_LINE_TICK}
                  type="number"
                  dataKey="y"
                  name={render.y_axis?.label}
                  tickLine={false}
                  axisLine={false}
                  width={primaryWidth}
                  label={titleOf(render.y_axis?.label, 'primary')}
                  scale={render.y_axis?.type === 'log' ? 'log' : 'auto'}
                  // The whole-second ticks the axis takes explicitly are its domain, so a tick past the data is still inside the plot.
                  domain={primaryTicks ? [primaryTicks[0], primaryTicks[primaryTicks.length - 1]] : ['auto', 'auto']}
                  padding={bubblePadding.y}
                  allowDecimals={!wholeTicks}
                  {...(wholeTicks && render.y_axis?.type !== 'log' ? { tickCount: wholeTickCountOf(scatterPrimaryValues(), render.reference_lines, compoundUnit === 'ms') } : {})}
                  {...(primaryTicks ? { ticks: primaryTicks } : {})}
                  tickFormatter={valueTickText('primary')}
                />
                {scatterSecondary ? (
                  <YAxis
                    yAxisId="secondary"
                    tick={ONE_LINE_TICK}
                    orientation="right"
                    type="number"
                    dataKey="y"
                    name={render.y_axis_secondary?.label}
                    tickLine={false}
                    axisLine={false}
                    width={secondaryWidth}
                    label={titleOf(render.y_axis_secondary?.label, 'secondary')}
                    scale={render.y_axis_secondary?.type === 'log' ? 'log' : 'auto'}
                    domain={['auto', 'auto']}
                    padding={bubblePadding.y}
                    tickFormatter={valueTickText('secondary')}
                  />
                ) : null}
                <ChartTooltip
                  content={(props) => {
                    // A labelled point names itself over its values; an empty one is no label, as in the Label column.
                    const pointLabel = (props.payload?.[0]?.payload as { label?: unknown } | undefined)?.label;
                    return (
                      <PlotTooltipContent
                        {...props}
                        hideLabel={!saysSomething(pointLabel)}
                        labelFormatter={() => pointLabel as string}
                        formatter={tooltipFormatter((key, value, item) => {
                          if (key === 'x') return xText(value);
                          // The size shows as delivered: the drawn value is the bubble's area.
                          if (key === 'z') return formatSize(((item as { payload?: { size?: number | null } } | undefined)?.payload?.size ?? null) as number | null);
                          const series = Number((item as { payload?: { series?: unknown } } | undefined)?.payload?.series);
                          return Number.isInteger(series) ? formatSeries(series)(value) : format(value);
                        })}
                      />
                    );
                  }}
                />
                {legendOf(legend)}
                {sized ? <ZAxis zAxisId="size" type="number" dataKey="z" name={sizeLabel} domain={[0, bubbles.largest]} range={[0, bubbles.largest]} /> : null}
                {referenceLinesOf(render.reference_lines, false, axis)}
                {data.series.map((series, index) => (
                  <Scatter
                    key={index}
                    name={`s${index}`}
                    yAxisId={onSecondary(index) ? 'secondary' : 'primary'}
                    zAxisId={sized ? 'size' : undefined}
                    // A point with a null x has no position and is left out; each drawn point keeps its row of the values table for the pick.
                    data={series.points.flatMap((point, at) =>
                      point.x === null ? [] : [{ x: xOf(point.x), y: point.y, series: index, row: offsets[index] + at, label: point.label ?? null, ...(sized ? { z: bubbles.area(point.size), size: point.size ?? null } : {}) }],
                    )}
                    fill={`var(--color-s${index})`}
                    isAnimationActive={false}
                    onClick={
                      onPick
                        ? (entry: { payload?: { row?: unknown } }) => {
                            const row = Number(entry?.payload?.row);
                            if (Number.isInteger(row)) onPick(row, index);
                          }
                        : undefined
                    }
                  />
                ))}
              </ScatterChart>
            </ChartContainer>
          )}
        />
        <ValuesText caption={label} columns={table.columns} rows={table.rows.map((row, rowIndex) => row.map((value, index) => formatCell(rowIndex, index, value)))} />
      </div>
    );
  }

  const horizontal = render.orientation === 'horizontal';
  const stackTotals = render.stack_labels === 'total';
  const stackOf = (index: number) => {
    const option = optionOf(data.series[index].name);
    return typeOf(data.series[index].name) === 'bar' && option?.stack_group !== undefined ? `${option.y_axis === 'secondary' ? 'secondary' : 'primary'}:${option.stack_group}` : undefined;
  };
  // INVARIANT: `t<i>` holds a stack's delivered total only on the row of the bar of its stack that stands at the
  // stack's drawn end, and only where the bar has a value other than 0 there: a 0 bar draws no label, and a value
  // label lands at the end of the bar that carries it.
  if (stackTotals)
    for (const row of rows) {
      // A Recharts stack draws each of its bars from the running total before it to the one after, so the stack spans
      // its lowest running total to its highest, and its drawn end is the one its sum points to. The bar that reaches
      // that total carries the label; a last bar that points the other way ends inside the stack, where its label
      // would stand inside the bar before it. A sum of 0 keeps the last bar, whose own end is the sum.
      const stacks = new Map<string, { bars: { index: number; end: number }[]; total: number }>();
      data.series.forEach((_, index) => {
        const stack = stackOf(index);
        const value = row[`v${index}`];
        if (stack === undefined || typeof value !== 'number' || value === 0) return;
        const at = stacks.get(stack) ?? { bars: [], total: 0 };
        at.total += value;
        at.bars.push({ index, end: at.total });
        stacks.set(stack, at);
      });
      for (const { bars, total } of stacks.values()) {
        const at = endBarOf(bars, total);
        row[`t${at.index}`] = total;
      }
    }
  // INVARIANT: `l<i>` holds the point label of a line or area series: its delivered value, or for a stacked area the
  // stack's delivered total, on the row of the stack's last area with a value there. A line, or an area outside a stack
  // group, writes its labels by its own `point_labels` before the chart's; a stacked area by the chart's.
  const pointLabels = render.point_labels === 'always' || (render.series ?? []).some((option) => option.point_labels === 'always');
  if (pointLabels)
    for (const row of rows) {
      const tops = new Map<string, { index: number; total: number }>();
      data.series.forEach((series, index) => {
        const value = row[`v${index}`];
        const option = optionOf(series.name);
        const kind = typeOf(series.name);
        if ((kind !== 'line' && kind !== 'area') || typeof value !== 'number') return;
        if (kind === 'line' || option?.stack_group === undefined) {
          if ((option?.point_labels ?? render.point_labels) === 'always') row[`l${index}`] = value;
          return;
        }
        if (render.point_labels !== 'always') return;
        const stack = `${option.y_axis === 'secondary' ? 'secondary' : 'primary'}:${option.stack_group}`;
        tops.set(stack, { index, total: (tops.get(stack)?.total ?? 0) + value });
      });
      for (const { index, total } of tops.values()) row[`l${index}`] = total;
    }
  // The sizes and the point labels of the scatter series that carry them, on the row of their x, for the bubbles, the tooltip, the data view and the text alternative.
  const sizedSeries = data.series.flatMap((series, index) => (typeOf(series.name) === 'scatter' && series.points.some((point) => typeof point.size === 'number') ? [index] : []));
  const labelledSeries = data.series.flatMap((series, index) => (typeOf(series.name) === 'scatter' && series.points.some((point) => saysSomething(point.label)) ? [index] : []));
  // The rows of each x place, in order: a series' n-th point at a place has the n-th of them, as rowsOf keyed it.
  const rowsAt = new Map<string, Row[]>();
  if (sizedSeries.length > 0 || labelledSeries.length > 0)
    for (const row of rows) {
      const key = placeKey(row.x ?? null);
      const list = rowsAt.get(key);
      if (list) list.push(row);
      else rowsAt.set(key, [row]);
    }
  for (const index of new Set([...sizedSeries, ...labelledSeries])) {
    const repeats = new Map<string, number>();
    for (const point of data.series[index].points) {
      // A point with a null x has no row on a value or time axis.
      if (axis !== 'category' && point.x === null) continue;
      const value = placeKey(placeOf(point.x, axis));
      const repeat = repeats.get(value) ?? 0;
      repeats.set(value, repeat + 1);
      const row = rowsAt.get(value)?.[repeat];
      if (!row) continue;
      if (labelledSeries.includes(index)) row[`label${index}`] = point.label ?? null;
      if (!sizedSeries.includes(index)) continue;
      row[`size${index}`] = point.size ?? null;
      row[`z${index}`] = bubbles.area(point.size);
    }
  }
  const table: ValuesTable = {
    columns: [
      xLabel,
      ...data.series.map((series) => series.name ?? ''),
      ...labelledSeries.map((index) => `${data.series[index].name ?? ''}: ${texts.columns.label}`),
      ...sizedSeries.map((index) => `${data.series[index].name ?? ''}: ${sizeLabel}`),
    ],
    rows: rows.map((row) => [
      row.x ?? null,
      ...data.series.map((_, index) => row[`v${index}`] ?? null),
      ...labelledSeries.map((index) => row[`label${index}`] ?? null),
      ...sizedSeries.map((index) => row[`size${index}`] ?? null),
    ]),
  };
  const formatColumn = (column: number) => (value: string | number | null) =>
    column === 0 ? xText(value) : column <= data.series.length ? formatSeries(column - 1)(value) : column <= data.series.length + labelledSeries.length ? format(value) : formatSize(value);
  const share = new Intl.NumberFormat(locale, { style: 'percent', maximumFractionDigits: 1 });

  // Value labels: `auto` writes them when each bar is wide enough. Bars of one stack share a slot; Recharts gives the slots 80% of a category.
  const barSlotOf = data.series.map((series, index) => (typeOf(series.name) === 'bar' ? (optionOf(series.name)?.stack_group ?? `s${index}`) : null));
  // The bar slots of a category in the order Recharts draws them side by side, and each bar series' place among them.
  const barSlotOrder = [...new Set(barSlotOf)].filter((slot) => slot !== null);
  const barSlots = barSlotOrder.length;
  const barPlaceOf = barSlotOf.map((slot) => (slot === null ? -1 : barSlotOrder.indexOf(slot)));
  // A rotated label runs left of its tick: the first category's label can pass the y axis, so the chart keeps that room and the plot is narrower by it.
  // A turned label takes room along its own line, under the plot: at most a third of the chart's height, so a long
  // category name is cut rather than growing the axis. A level label's room is its tick's slot, set further down.
  const turnedChars = angle === 0 || axis !== 'category' ? Infinity : turnedCharsOf(angle);
  const firstLabel = rows.length > 0 ? Math.min(turnedChars, tickText(rows[0].x ?? null).length) : 0;
  const rotatedOverhang = horizontal ? 0 : overhangOf(angle, firstLabel);
  const longest = Math.min(turnedChars, rows.reduce((max, row) => Math.max(max, tickText(row.x ?? null).length), 0));
  // A horizontal chart writes its categories beside the plot: the axis takes their width, up to a third of the chart.
  const categoryWidth = Math.min(Math.ceil(longest * TICK_CHAR_WIDTH) + 12, Math.max(48, Math.round(width / 3))) + (xAxisTitle ? AXIS_TITLE : 0);
  // A value axis along a horizontal chart is as tall as its ticks, and its own title when it has one.
  const valueAxisHeight = (side: 'primary' | 'secondary') => 30 + ((side === 'primary' ? render.y_axis : render.y_axis_secondary)?.label ? AXIS_TITLE : 0);
  const valueAxesHeight = valueAxisHeight('primary') + (secondary ? valueAxisHeight('secondary') : 0) + 8;
  // `tick_labels: all` names every category of a horizontal chart: each takes a tick line, or a value label and its gap
  // when bars write values, so the chart is as tall as its categories need and its cell scrolls.
  const categoryRoom = barSlots > 0 && (render.value_labels ?? 'never') !== 'never' ? VALUE_LABEL_HEIGHT + VALUE_LABEL_GAP : TICK_TEXT_HEIGHT;
  const namedHeight = horizontal && render.x_axis?.tick_labels === 'all' ? rows.length * categoryRoom + valueAxesHeight : 0;
  // A horizontal bar's thickness: its share of the plot's height.
  const plotHeight = Math.max(height, namedHeight) - valueAxesHeight;

  // Category tick labels: each category is labelled, its label cut with an ellipsis to the room its tick has (the slot's
  // width on an upright chart, the category axis on a horizontal one, a third of the height when turned), with the full
  // name on hover. Only where a slot cannot hold even a short label does the axis label every 2nd, 3rd... category.
  // A value or time axis draws its own few number ticks, which minTickGap keeps apart.
  const categories = axis === 'category';
  const level = !horizontal && angle === 0;
  // `every` writes each level category label whole where the plot holds one. The plot keeps room left of it for the
  // first label and right of it for the last labelled one. Its step is judged on the plot less the left room and the
  // most room the right one can take, so the room kept never cuts a label or brings two together.
  const every = level && categories && rows.length > 0 && render.x_axis?.tick_labels === 'every';
  const rightGap = secondary ? secondaryWidth : 8;
  const halfOf = (row: number) => Math.ceil((tickText(rows[row].x ?? null).length * TICK_CHAR_WIDTH) / 2);
  const longestHalf = Math.ceil((longest * TICK_CHAR_WIDTH) / 2);
  const wholeLeft = every ? marginOf(halfOf(0), primaryWidth, levelPlotWidth - Math.max(0, longestHalf - rightGap)) : 0;
  const mostWholeRight = every ? marginOf(longestHalf, rightGap, levelPlotWidth - wholeLeft) : 0;
  const whole = every && levelPlotWidth - wholeLeft - mostWholeRight >= longest * TICK_CHAR_WIDTH + 8;
  const needed = horizontal ? TICK_TEXT_HEIGHT : level ? (whole ? longest : Math.min(longest, MIN_LABEL_CHARS + 1)) * TICK_CHAR_WIDTH + 8 : TICK_TEXT_HEIGHT / sine;
  const slotIn = (length: number) => (rows.length > 0 ? length / rows.length : 0);
  // The step is judged before the room kept at the plot's edges, so that room never changes which categories are labelled.
  const edgelessSlot = slotIn(horizontal ? plotHeight : levelPlotWidth - rotatedOverhang - (whole ? wholeLeft + mostWholeRight : 0));
  const tickStep = edgelessSlot > 0 ? Math.max(1, Math.ceil(needed / edgelessSlot)) : 1;
  const lastLabelled = rows.length - 1 - ((rows.length - 1) % tickStep);
  const wholeRight = whole ? marginOf(halfOf(lastLabelled) - (rows.length - 1 - lastLabelled) * edgelessSlot, rightGap, levelPlotWidth - wholeLeft) : 0;
  // Without bars the first and the last tick stand on the plot's edges, and a labelled one runs past its edge: a level
  // label by half its width, cut to the room of a plot without edge room, which only narrows the plot and so never
  // lengthens a cut; a turned label ends at its tick, its line about a line's height right of it.
  const edgeTicks = !horizontal && categories && bands === 0 && rows.length > 1;
  const edgeRunOf = (row: number) => {
    if (!edgeTicks || row % tickStep !== 0) return 0;
    if (!level) return Math.ceil(TICK_TEXT_HEIGHT * sine);
    const shown = cutLabel(tickText(rows[row].x ?? null), charsIn(tickStep * edgelessSlot - 8));
    return Math.ceil((shown.length * TICK_CHAR_WIDTH) / 2);
  };
  const leftRoom = whole ? wholeLeft : level ? leftMarginOf(edgeRunOf(0)) : rotatedOverhang;
  const rightRoom = whole ? wholeRight : Math.max(0, edgeRunOf(rows.length - 1) - rightGap);
  const plotWidth = horizontal ? width - categoryWidth - 8 : levelPlotWidth - leftRoom - rightRoom;
  const slot = slotIn(horizontal ? plotHeight : plotWidth);
  const labelChars = horizontal ? charsIn(categoryWidth - 12 - (xAxisTitle ? AXIS_TITLE : 0)) : level ? charsIn(tickStep * slot - 8) : turnedChars;

  const barWidth = barSlots > 0 && rows.length > 0 ? Math.min(((horizontal ? plotHeight : plotWidth) * 0.8) / rows.length / barSlots, render.max_bar_width ?? Infinity) : 0;
  const labels = render.value_labels ?? 'never';
  // A horizontal bar needs the height of its value's line, a vertical one the width of a value.
  const showValues = barSlots > 0 && (labels === 'always' || (labels === 'auto' && barWidth >= (horizontal ? VALUE_LABEL_HEIGHT + 2 : MIN_LABELLED_BAR)));
  // Value labels thin out as the category ticks do, to every 2nd, 3rd... bar where a label would touch the next one,
  // judged by the longest value. The bars stand in one sequence, the slots of each category side by side: two of them
  // are at least a bar's width apart, or a category's when each category has one slot.
  const valueKeyOf = (index: number) => (stackTotals && stackOf(index) !== undefined ? `t${index}` : `v${index}`);
  const longestValue = rows.reduce(
    (most, row) =>
      data.series.reduce((longer, series, index) => {
        const value = row[valueKeyOf(index)];
        return typeOf(series.name) === 'bar' && typeof value === 'number' ? Math.max(longer, labelSeries(index)(value).length) : longer;
      }, most),
    0,
  );
  const valueRoom = (horizontal ? VALUE_LABEL_HEIGHT : longestValue * LABEL_CHAR_WIDTH) + VALUE_LABEL_GAP;
  const barPitch = barSlots > 1 ? barWidth : slot;
  const valueStep = barPitch > 0 ? Math.max(1, Math.ceil(valueRoom / barPitch)) : 1;
  const writesValue = (row: number, index: number) => showValues && (row * barSlots + barPlaceOf[index]) % valueStep === 0;
  // Point labels thin out as the value labels do, by the longest one. Without bands the first and the last point stand on
  // the plot's edges, where a label ends at the edge, half its width nearer its neighbour: the step leaves that room too.
  const longestPoint = rows.reduce((most, row) => data.series.reduce((longer, _, index) => (typeof row[`l${index}`] === 'number' ? Math.max(longer, labelSeries(index)(row[`l${index}`] as number).length) : longer), most), 0);
  const onEdges = !horizontal && bands === 0;
  const pointPitch = onEdges ? plotWidth / Math.max(1, rows.length - 1) : slot;
  const pointRoom = horizontal ? VALUE_LABEL_HEIGHT + VALUE_LABEL_GAP : longestPoint * LABEL_CHAR_WIDTH * (onEdges ? 1.5 : 1) + VALUE_LABEL_GAP;
  const pointStep = pointPitch > 0 ? Math.max(1, Math.ceil(pointRoom / pointPitch)) : 1;
  // The line that the point labels of a series keep clear of: the series' drawn values, or for a stacked area the top of
  // its stack, where its labels stand. A category's rows are steps apart: as many steps as rows with bands, one fewer
  // from edge to edge. A horizontal chart's labels stay above their points.
  const areaStackOf = (index: number) => {
    const option = optionOf(data.series[index].name);
    return typeOf(data.series[index].name) === 'area' && option?.stack_group !== undefined ? `${option.y_axis === 'secondary' ? 'secondary' : 'primary'}:${option.stack_group}` : undefined;
  };
  const labelLineOf = (index: number): LabelLine | undefined => {
    if (horizontal) return undefined;
    const stack = areaStackOf(index);
    const members = stack === undefined ? [index] : data.series.flatMap((_, other) => (areaStackOf(other) === stack ? [other] : []));
    const values = rows.map((row) => {
      const drawn = members.flatMap((member) => (typeof row[`s${member}`] === 'number' ? [row[`s${member}`] as number] : []));
      return drawn.length > 0 ? drawn.reduce((sum, value) => sum + value, 0) : undefined;
    });
    return { axis: onSecondary(index) ? 'secondary' : 'primary', xs: rows.map((row) => row.x ?? null), values, steps: axis === 'category' ? (bands > 0 ? rows.length : rows.length - 1) : undefined };
  };

  const categoryTick = (base: typeof TICK) => (props: TextProps & { payload?: { value?: string | number } }) => {
    const full = tickText(props.payload?.value ?? null);
    return <CategoryTick {...props} {...base} full={full} shown={cutLabel(full, labelChars)} />;
  };
  // The row of a series' last drawn point, where its name goes; not the last row, which may hold only other series.
  const lastDrawn = (index: number) => rows.reduce((last, row, at) => (typeof row[`v${index}`] === 'number' ? at : last), -1);
  const hasEndLabel = data.series.some((series) => optionOf(series.name)?.label);
  // The rows of each line or area series' extreme marks: the lowest and the highest delivered value, the first in axis order on ties; nulls are skipped.
  const extremesOf = (index: number): ExtremeRows => {
    const asked = optionOf(data.series[index].name)?.mark_extremes;
    if (asked === undefined) return {};
    let min = -1;
    let max = -1;
    rows.forEach((row, at) => {
      const value = row[`v${index}`];
      if (typeof value !== 'number') return;
      if (min < 0 || value < (rows[min][`v${index}`] as number)) min = at;
      if (max < 0 || value > (rows[max][`v${index}`] as number)) max = at;
    });
    if (min < 0) return {};
    return { ...(asked !== 'max' ? { min } : {}), ...(asked !== 'min' ? { max } : {}) };
  };
  const hasMaxMark = data.series.some((_, index) => extremesOf(index).max !== undefined);
  // The tops of the value labels at a row, where an end label there must not be drawn: a stacked bar's label sits at its stack's running total.
  // The drawn value counts: under a percent stack, a bar stands at its share.
  const labelledTops = (rowIndex: number): LabelledTop[] => {
    if (!showValues) return [];
    const row = rows[rowIndex];
    const totals = new Map<string, number>();
    return data.series.flatMap((series, index) => {
      const value = row?.[`s${index}`];
      // A zero-height bar has no value label.
      if (typeOf(series.name) !== 'bar' || typeof value !== 'number' || value === 0) return [];
      const option = optionOf(series.name);
      const axis = option?.y_axis === 'secondary' ? 'secondary' : 'primary';
      const stack = option?.stack_group === undefined ? undefined : `${axis}:${option.stack_group}`;
      const top = stack === undefined ? value : (totals.get(stack) ?? 0) + value;
      if (stack !== undefined) totals.set(stack, top);
      if (!writesValue(rowIndex, index)) return [];
      if (stackTotals && stack !== undefined && typeof row[`t${index}`] !== 'number') return [];
      return [{ axis, value: top, below: value < 0 } as LabelledTop];
    });
  };
  // A series' own extreme label at its last point is a box its end label keeps clear of too.
  const extremeTops = (index: number, rowIndex: number): LabelledTop[] => {
    const marks = extremesOf(index);
    const value = rows[rowIndex]?.[`s${index}`];
    if (typeof value !== 'number' || (marks.max !== rowIndex && marks.min !== rowIndex)) return [];
    return [{ axis: onSecondary(index) ? 'secondary' : 'primary', value, below: marks.max !== rowIndex }];
  };

  // The value axes: upright on a vertical chart, along the bottom (and the top for the secondary one) on a horizontal chart.
  const valueAxis = (side: 'primary' | 'secondary') => {
    const options = side === 'primary' ? render.y_axis : render.y_axis_secondary;
    const log = !percentAxis(side) && options?.type === 'log';
    const whole = wholeTicks && side === 'primary' && !percentAxis(side);
    const common = {
      allowDecimals: !whole,
      // A log axis keeps the ticks of its own scale, which can be fractional: exempt from the whole-tick promise, so no explicit ticks are built for it.
      ...(whole && !log ? { tickCount: wholeTickCountOf(primaryAxisValues, render.reference_lines, compoundUnit === 'ms') } : {}),
      // The primary axis takes its explicit ticks, the array the width estimate measures too (`primaryTicks`).
      ...(side === 'primary' && primaryTicks ? { ticks: primaryTicks } : {}),
      tick: TICK,
      tickLine: false,
      axisLine: false,
      scale: log ? ('log' as const) : ('auto' as const),
      domain: percentAxis(side) ? [0, 1] : log ? ['auto', 'auto'] : undefined,
      tickFormatter: (value: number) => (percentAxis(side) ? formatShare(share, value) : valueTickText(side)(value)),
    };
    if (horizontal)
      return (
        <XAxis
          key={side}
          xAxisId={side}
          type="number"
          orientation={side === 'primary' ? 'bottom' : 'top'}
          height={valueAxisHeight(side)}
          label={titleOf(options?.label, side === 'primary' ? 'x' : 'xTop')}
          minTickGap={24}
          {...common}
        />
      );
    return (
      <YAxis
        key={side}
        yAxisId={side}
        orientation={side === 'primary' ? 'left' : 'right'}
        width={side === 'primary' ? primaryWidth : secondaryWidth}
        label={titleOf(options?.label, side)}
        {...common}
        tick={ONE_LINE_TICK}
      />
    );
  };
  // A series' axes: a vertical chart names its value axis as the y axis; a horizontal one its value axis as the x axis and the categories as the y axis.
  const axesOf = (index: number) => {
    const side = onSecondary(index) ? 'secondary' : 'primary';
    return horizontal ? { xAxisId: side, yAxisId: CATEGORY_AXIS } : { yAxisId: side };
  };

  return (
    <div ref={measure} className={styles.fill} role="figure" aria-label={label} style={namedHeight > 0 ? { minBlockSize: namedHeight } : undefined}>
      <ChartShell
        drillDown={render.drill_down === true}
        pick={pick}
        laidOut={laidOut}
        table={table}
        label={texts.dataOf(label)}
        texts={texts}
        format={(value, column) => formatColumn(column)(value)}
        locale={locale}
        container={container}
        draw={(onPick) => (
          <ChartContainer config={config} style={FILL}>
            <ComposedChart
              data={rows}
              layout={horizontal ? 'vertical' : 'horizontal'}
              maxBarSize={render.max_bar_width}
              margin={{
                top: horizontal ? 8 : (showValues || pointLabels) && hasEndLabel ? 34 : showValues || pointLabels || hasEndLabel || hasMaxMark ? 20 : 8,
                // A horizontal chart writes bar values and line names right of their ends.
                right: horizontal ? (showValues || hasEndLabel ? 48 : 16) : (secondary ? 0 : 8) + rightRoom,
                bottom: 0,
                left: leftRoom,
              }}
              onClick={
                onPick
                  ? (state) => {
                      const index = pickIndexOf(state);
                      if (index !== null) onPick(index);
                    }
                  : undefined
              }
            >
              {/* The tooltip of the composed chart stands on a whole row, never on one series. */}
              {pick ? (
                <KeyboardPick
                  markOf={(point) => {
                    const row = rows.indexOf(point as Row);
                    return row >= 0 ? { row } : null;
                  }}
                />
              ) : null}
              <CartesianGrid vertical={horizontal} horizontal={!horizontal} />
              {horizontal ? (
                <YAxis
                  yAxisId={CATEGORY_AXIS}
                  dataKey="x"
                  type="category"
                  width={categoryWidth}
                  tick={categoryTick(ONE_LINE_TICK)}
                  tickFormatter={(value: string | number) => cutLabel(tickText(value), labelChars)}
                  label={titleOf(xAxisTitle, 'primary')}
                  tickLine={false}
                  axisLine={false}
                  minTickGap={0}
                  interval={tickStep - 1}
                />
              ) : (
                <XAxis
                  dataKey="x"
                  type={axis === 'category' ? 'category' : 'number'}
                  domain={axis === 'category' ? undefined : xDomain}
                  {...(axis === 'value' ? { allowDecimals: !xWholeTicks, ...(xWholeTicks ? { tickCount: wholeTickCountOf(xValues, undefined, xMsUnit) } : {}), ...(xTicks ? { ticks: xTicks } : {}) } : {})}
                  tickFormatter={(value: string | number) => (categories ? cutLabel(tickText(value), labelChars) : tickText(value))}
                  label={titleOf(xAxisTitle, 'x')}
                  tickLine={false}
                  axisLine={false}
                  minTickGap={categories ? 0 : 24}
                  interval={categories ? tickStep - 1 : undefined}
                  {...xTick}
                  {...(categories ? { tick: categoryTick(xTick.tick) } : {})}
                  height={xAxisHeight(longest)}
                />
              )}
              {valueAxis('primary')}
              {secondary ? valueAxis('secondary') : null}
              {sizedSeries.map((index) => (
                <ZAxis key={`z${index}`} zAxisId={`z${index}`} type="number" dataKey={`z${index}`} name={sizeLabel} domain={[0, bubbles.largest]} range={[0, bubbles.largest]} />
              ))}
              <ChartTooltip
                // INVARIANT: the tooltip and the pick read the axis the tooltip names, axis 0 by default; a horizontal chart's categories stand on CATEGORY_AXIS.
                axisId={horizontal ? CATEGORY_AXIS : undefined}
                content={(props) => (
                  <PlotTooltipContent
                    {...props}
                    // Only the series delivered at the hovered x: a drawn-only value between a line's own points is never shown.
                    // An entry's name is its dataKey (`s<i>`), the Recharts fallback for an item without a `name`.
                    payload={props.payload?.filter((item) => `v${String(item.name).slice(1)}` in ((item.payload as Row | undefined) ?? {}))}
                    // The kit resolves a numeric label through the config, so the x and its name come from the hovered row itself.
                    labelFormatter={(value, payload) => {
                      const row = (payload?.[0] as { payload?: Row } | undefined)?.payload;
                      if (typeof row?.xLabel === 'string') return row.xLabel;
                      return xText(row?.x === undefined ? (value as string | number) : row.x);
                    }}
                    // The delivered value, not the drawn one, which is a running total on a stacked line or a share under a
                    // percent stack; there the share follows it, and a sized point's size. A labelled scatter point names
                    // itself before its value, as the scatter chart names it over its values; an empty or blank label is no
                    // label, as in the Label column.
                    formatter={tooltipFormatter((key, value, item) => {
                      const row = (item as { payload?: Row } | undefined)?.payload;
                      const index = Number(key.slice(1));
                      const delivered = row?.[`v${index}`];
                      const text = formatSeries(index)(typeof delivered === 'number' ? delivered : value);
                      const label = labelledSeries.includes(index) && saysSomething(row?.[`label${index}`]) ? String(row?.[`label${index}`]) : '';
                      const part = row?.[`p${index}`];
                      const size = row?.[`size${index}`];
                      return [label, text, typeof part === 'number' ? `(${formatShare(share, part)})` : '', typeof size === 'number' ? `${sizeLabel} ${formatSize(size)}` : ''].filter(Boolean).join(' ');
                    })}
                  />
                )}
              />
              {legendOf(legend)}
              {referenceLinesOf(render.reference_lines, horizontal, axis)}
              {data.series.map((series, index) => {
                const key = `s${index}`;
                const option = optionOf(series.name);
                const axes = axesOf(index);
                const dash = option?.line_style === 'dashed' ? '4 4' : undefined;
                const last = lastDrawn(index);
                const name = option?.label ? (
                  <LabelList dataKey={key} content={<EndLabel text={option.label} last={last} tops={horizontal ? [] : [...labelledTops(last), ...extremeTops(index, last)]} horizontal={horizontal} />} />
                ) : null;
                const marks = extremesOf(index);
                const extremes =
                  marks.min !== undefined || marks.max !== undefined ? (
                    <LabelList
                      dataKey={key}
                      content={
                        <ExtremeMark
                          marks={marks}
                          color={`var(--color-${key})`}
                          horizontal={horizontal}
                          labelled={!compact}
                          text={(row) => {
                            const value = rows[row]?.[`v${index}`];
                            return typeof value === 'number' ? labelSeries(index)(value) : '';
                          }}
                        />
                      }
                    />
                  ) : null;
                const points = pointLabels ? (
                  <LabelList valueAccessor={(entry: { payload?: Row }, row: number) => (row % pointStep === 0 ? entry.payload?.[`l${index}`] : undefined)} content={<PointLabel text={labelSeries(index)} line={labelLineOf(index)} />} />
                ) : null;
                // The hover dot marks a delivered point only, never a drawn-only value between a line's points.
                const activeDot = (dot: { cx?: number; cy?: number; payload?: Row }) =>
                  typeof dot.payload?.[`v${index}`] === 'number' ? <circle cx={dot.cx} cy={dot.cy} r={4} fill={`var(--color-${key})`} stroke="var(--background)" strokeWidth={2} /> : <g />;
                // A delivered point with no drawn value on either side has no segment, so a dot shows it.
                const has = (row: number, value: 'v' | 's') => typeof rows[row]?.[`${value}${index}`] === 'number';
                const loneDot = (dot: { cx?: number; cy?: number; index?: number }) => {
                  const at = dot.index ?? -1;
                  return has(at, 'v') && !has(at - 1, 's') && !has(at + 1, 's') ? <circle key={at} cx={dot.cx} cy={dot.cy} r={3} fill={`var(--color-${key})`} /> : <g key={at} />;
                };
                switch (typeOf(series.name)) {
                  case 'bar':
                    return (
                      <Bar
                        key={key}
                        {...axes}
                        dataKey={key}
                        stackId={option?.stack_group}
                        fill={`var(--color-${key})`}
                        radius={option?.stack_group ? 0 : horizontal ? [0, 3, 3, 0] : [3, 3, 0, 0]}
                        isAnimationActive={false}
                        onClick={
                          onPick
                            ? (_entry: unknown, barIndex: number, event?: { stopPropagation?: () => void }) => {
                                // The bar names its series: the click on the band behind it must not pick the whole row after it.
                                event?.stopPropagation?.();
                                onPick(barIndex, index);
                              }
                            : undefined
                        }
                      >
                        {/* The label shows the delivered value, also where the bar stands at its share of a percent stack. */}
                        {showValues ? (
                          <LabelList
                            valueAccessor={(entry: { payload?: Row }, row: number) => (writesValue(row, index) ? entry.payload?.[valueKeyOf(index)] : undefined)}
                            position={horizontal ? 'right' : 'top'}
                            offset={4}
                            className={styles.valueLabel}
                            formatter={(value) => (typeof value === 'number' ? labelSeries(index)(value) : '')}
                          />
                        ) : null}
                      </Bar>
                    );
                  case 'area':
                    return (
                      <Area key={key} {...axes} dataKey={key} stackId={option?.stack_group} type="monotone" stroke={`var(--color-${key})`} strokeDasharray={dash} fill={`var(--color-${key})`} fillOpacity={0.12} strokeWidth={2} activeDot={activeDot} isAnimationActive={false}>
                        {name}
                        {extremes}
                        {points}
                      </Area>
                    );
                  case 'scatter':
                    // Named by its key like the scatter chart's own points: without a name Recharts builds the
                    // tooltip entry of a scatter with no name at all, and the tooltip's payload filter drops it.
                    return <Scatter key={key} {...axes} name={key} zAxisId={sizedSeries.includes(index) ? `z${index}` : undefined} dataKey={key} fill={`var(--color-${key})`} isAnimationActive={false} />;
                  default:
                    return (
                      <Line key={key} {...axes} dataKey={key} type="monotone" stroke={`var(--color-${key})`} strokeDasharray={dash} strokeWidth={2} dot={loneDot} activeDot={activeDot} isAnimationActive={false}>
                        {name}
                        {extremes}
                        {points}
                      </Line>
                    );
                }
              })}
            </ComposedChart>
          </ChartContainer>
        )}
      />
      <ValuesText caption={label} columns={table.columns} rows={table.rows.map((values) => values.map((value, column) => formatColumn(column)(value)))} />
    </div>
  );
}
