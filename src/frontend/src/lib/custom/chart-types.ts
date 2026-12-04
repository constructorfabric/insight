import type {
  BarWidget,
  Plotted,
  StoredMetric,
  Widget,
} from "@/api/custom-client";

export type ChartKind =
  | "line"
  | "area"
  | "bar"
  | "horizontal-bar"
  | "percent-bar"
  | "horizontal-percent-bar"
  | "pie"
  | "treemap"
  | "heatmap"
  | "calendar";

export interface ChartChoice {
  kind: ChartKind;
  label: string;
}

interface Plot {
  category: string;
  measure: string | string[];
  series?: string;
  compare?: boolean;
  calendar?: boolean;
}

type OneMeasure = Plot & { measure: string };

interface Shape {
  kind: ChartKind;
  label: (plot: Plot) => string;
  fits: (plot: Plot) => boolean;
  narrows: (plot: Plot) => string[];
  draw: (plot: Plot, from: Widget) => Widget | undefined;
}

const BUCKET = "bucket";

const always = () => true;
const grouped = (plot: Plot) => plot.series !== undefined;
const oneMeasure = (plot: Plot): plot is OneMeasure =>
  typeof plot.measure === "string";
const ofOneMeasure =
  (draw: (plot: OneMeasure, from: Widget) => Widget) =>
  (plot: Plot, from: Widget) =>
    oneMeasure(plot) ? draw(plot, from) : undefined;
const byCategory = (plot: Plot) => [plot.category];
const byCategoryAndSeries = (plot: Plot) =>
  plot.series === undefined ? [plot.category] : [plot.category, plot.series];

const SHAPES: readonly Shape[] = [
  {
    kind: "line",
    label: () => "Line",
    fits: always,
    narrows: byCategory,
    draw: (plot, from) => ({ type: "line", ...cartesian(plot, from) }),
  },
  {
    kind: "area",
    label: () => "Area",
    fits: always,
    narrows: byCategory,
    draw: (plot, from) => ({ type: "area", ...cartesian(plot, from) }),
  },
  {
    kind: "bar",
    label: (plot) => (grouped(plot) ? "Stacked bar" : "Bar"),
    fits: always,
    narrows: byCategory,
    draw: (plot, from) => bar(plot, from, {}),
  },
  {
    kind: "horizontal-bar",
    label: (plot) =>
      grouped(plot) ? "Horizontal stacked bar" : "Horizontal bar",
    fits: always,
    narrows: byCategory,
    draw: (plot, from) => bar(plot, from, { horizontal: true }),
  },
  {
    kind: "percent-bar",
    label: () => "100% stacked bar",
    fits: grouped,
    narrows: byCategory,
    draw: (plot, from) => bar(plot, from, { stack: "percent" }),
  },
  {
    kind: "horizontal-percent-bar",
    label: () => "Horizontal 100% stacked bar",
    fits: grouped,
    narrows: byCategory,
    draw: (plot, from) =>
      bar(plot, from, { horizontal: true, stack: "percent" }),
  },
  {
    kind: "pie",
    label: () => "Pie",
    fits: (plot) => oneMeasure(plot) && !grouped(plot) && !plot.calendar,
    narrows: byCategory,
    draw: ofOneMeasure((plot, from) => ({
      type: "pie",
      ...base(from),
      label: plot.category,
      value: plot.measure,
    })),
  },
  {
    kind: "treemap",
    label: () => "Treemap",
    fits: grouped,
    narrows: byCategoryAndSeries,
    draw: ofOneMeasure((plot, from) => ({
      type: "treemap",
      ...base(from),
      label: plot.category,
      ...(plot.series === undefined ? {} : { group: plot.series }),
      value: plot.measure,
    })),
  },
  {
    kind: "heatmap",
    label: () => "Heatmap",
    fits: grouped,
    narrows: byCategoryAndSeries,
    draw: ofOneMeasure((plot, from) => ({
      type: "heatmap",
      ...base(from),
      x: plot.category,
      y: plot.series,
      value: plot.measure,
    })),
  },
  {
    kind: "calendar",
    label: () => "Calendar heatmap",
    fits: (plot) =>
      oneMeasure(plot) && !grouped(plot) && plot.category === BUCKET,
    narrows: byCategory,
    draw: ofOneMeasure((plot, from) => ({
      type: "heatmap",
      ...base(from),
      x: plot.category,
      value: plot.measure,
    })),
  },
];

// INVARIANT: the backend refuses a widget whose `detail` metric lacks a column the widget narrows by.
export function chartChoices(
  widget: Widget,
  detailColumns: readonly string[] | undefined
): ChartChoice[] {
  const plot = plotOf(widget);
  if (!plot) return [];

  const current = SHAPES.find((shape) => shape.kind === chartKind(widget));
  const narrowed = new Set([
    ...(current?.narrows(plot) ?? []),
    ...(detailColumns ?? []),
  ]);
  const detailHolds = (shape: Shape) =>
    widget.detail === undefined ||
    shape.narrows(plot).every((column) => narrowed.has(column));

  return SHAPES.filter(
    (shape) => shape === current || (shape.fits(plot) && detailHolds(shape))
  ).map((shape) => ({ kind: shape.kind, label: shape.label(plot) }));
}

export function detailColumns({ definition, clock }: StoredMetric): string[] {
  return [
    ...(clock ? [BUCKET] : []),
    ...definition.fields.map((field) => field.as_name),
  ];
}

export function switchedTo(
  widget: Widget,
  kind: ChartKind
): Widget | undefined {
  const plot = plotOf(widget);
  const shape = SHAPES.find((one) => one.kind === kind);
  if (!plot || !shape) return undefined;
  if (kind !== chartKind(widget) && !shape.fits(plot)) return undefined;

  return shape.draw(plot, widget);
}

export function chartKind(widget: Widget): ChartKind | undefined {
  switch (widget.type) {
    case "line":
    case "area":
    case "pie":
    case "treemap":
      return widget.type;
    case "bar":
      return widget.stack === "percent"
        ? widget.horizontal
          ? "horizontal-percent-bar"
          : "percent-bar"
        : widget.horizontal
          ? "horizontal-bar"
          : "bar";
    case "heatmap":
      return widget.y === undefined ? "calendar" : "heatmap";
    case "table":
    case "stat":
    case "funnel":
    case "scatter":
      return undefined;
  }
}

function plotOf(widget: Widget): Plot | undefined {
  switch (widget.type) {
    case "line":
    case "area":
    case "bar":
      return {
        ...withSeries(widget.x, widget.y, widget.series),
        ...(widget.compare ? { compare: true } : {}),
      };
    case "pie":
      return { category: widget.label, measure: widget.value };
    case "treemap":
      return withSeries(widget.label, widget.value, widget.group);
    case "heatmap":
      return widget.y === undefined
        ? { category: widget.x, measure: widget.value, calendar: true }
        : withSeries(widget.x, widget.value, widget.y);
    case "table":
    case "stat":
    case "funnel":
    case "scatter":
      return undefined;
  }
}

function withSeries(
  category: string,
  measure: string | string[],
  series: string | undefined
): Plot {
  return series === undefined
    ? { category, measure }
    : { category, measure, series };
}

function base({ metric, title, detail }: Widget) {
  return {
    metric,
    ...(title === undefined ? {} : { title }),
    ...(detail === undefined ? {} : { detail }),
  };
}

function cartesian(plot: Plot, from: Widget) {
  const target = "target" in from ? from.target : undefined;

  return {
    ...base(from),
    x: plot.category,
    ...plotted(plot),
    ...(target === undefined ? {} : { target }),
  };
}

function plotted({ measure, series, compare }: Plot): Plotted {
  if (typeof measure !== "string") return { y: measure };
  if (series !== undefined) return { y: measure, series };
  return compare ? { y: measure, compare } : { y: measure };
}

function bar(
  plot: Plot,
  from: Widget,
  shape: Pick<BarWidget, "horizontal" | "stack">
): BarWidget {
  const drawn = from.type === "bar" ? from : undefined;

  return {
    type: "bar",
    ...cartesian(plot, from),
    ...(drawn?.labels === undefined ? {} : { labels: drawn.labels }),
    ...(drawn?.colors === undefined ? {} : { colors: drawn.colors }),
    ...shape,
  };
}
