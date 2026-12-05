import type { PickedMark } from "@gears-frontx/frontx-dashboard-root/contract";

import type { DrilldownPoint, Widget } from "@/api/custom-client";
import { POINT_ROLES } from "@/lib/custom/drilldown";
import type { FrontxAnswer } from "@/lib/custom/frontx-board";
import { rowsOfPeriods } from "@/lib/custom/frontx-runs";
import { dailyBuckets, type Grain } from "@/lib/custom/time-range";

type Row = Record<string, unknown>;
type Role = keyof DrilldownPoint;

const BUCKET = "bucket";

// INVARIANT: this is the DATE rule of the calendar transform in frontx-board.ts, so the calendar days count the same rows.
const DATE = /^\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])/;

// INVARIANT: each branch reads the rows in the order the widget's transform in frontx-board.ts delivers them, so a picked row of the values table names the same row here.
export function markPoint(
  widget: Widget,
  answer: FrontxAnswer,
  mark: PickedMark,
  range?: string,
  grain?: Grain
): DrilldownPoint | undefined {
  const started = bucketStarts(answer);
  const named = (row: unknown[]): Row =>
    Object.fromEntries(
      answer.columns.map((name, at) => [
        name,
        name === BUCKET ? started(row[at]) : row[at],
      ])
    );
  const rows = answer.rows.map(named);
  const picked = (
    list: Row[],
    roles: Partial<Record<Role, string | undefined>>
  ) => {
    const row = list.at(mark.row);
    return row && pointOf(row, roles);
  };

  switch (widget.type) {
    case "line":
    case "area":
    case "bar":
      if (widget.series === undefined) return picked(rows, { x: widget.x });
      return seriesPoint(answer, rows, mark, widget.x, widget.series);
    case "heatmap":
      if (widget.y !== undefined)
        return picked(
          rows.filter((row) => row[widget.value] != null),
          { x: widget.x, y: widget.y }
        );
      if (!dailyBuckets(range, grain)) return picked(rows, { x: widget.x });
      return picked(
        rows.filter((row) => isDate(row[widget.x])),
        { x: widget.x }
      );
    case "pie":
      return picked(rows, { label: widget.label });
    case "treemap":
      return picked(answer.shownRows.map(named), {
        label: widget.label,
        group: widget.group,
      });
    case "scatter": {
      const named = widget.label !== undefined || widget.series !== undefined;
      return picked(
        scatterRows(answer, rows, widget),
        named
          ? { label: widget.label, series: widget.series }
          : { x: widget.x, y: widget.y }
      );
    }
    default:
      return undefined;
  }
}

function pointOf(
  row: Row,
  roles: Partial<Record<Role, string | undefined>>
): DrilldownPoint {
  return Object.fromEntries(
    POINT_ROLES.flatMap((role) => {
      const column = roles[role];
      return column === undefined ? [] : [[role, row[column]]];
    })
  );
}

function isDate(value: unknown): boolean {
  return typeof value === "string" && DATE.test(value);
}

// INVARIANT: the service writes the day the range starts over the first ten characters of a bucket that starts before the range, and the period of its row keeps the start that a drilldown reads.
function bucketStarts(answer: FrontxAnswer): (value: unknown) => unknown {
  const at = answer.columns.indexOf(BUCKET);
  const starts = new Map<unknown, string>();
  for (const { start, rows } of rowsOfPeriods(answer) ?? []) {
    for (const row of rows) {
      const label = answer.rows[row]?.[at];
      if (
        typeof label === "string" &&
        label.slice(0, 10) !== start.slice(0, 10)
      )
        starts.set(label, start);
    }
  }

  return (value) => starts.get(value) ?? value;
}

// INVARIANT: every series carries every x in row order, so a picked row is an x place, and a picked series is one distinct series value.
function seriesPoint(
  answer: FrontxAnswer,
  rows: Row[],
  mark: PickedMark,
  x: string,
  series: string
): DrilldownPoint | undefined {
  const places = [...new Set(rows.map((row) => row[x]))];
  if (mark.row >= places.length) return undefined;

  const place = places[mark.row];
  const values = answer.distinct[series] ?? [];
  if (mark.series === undefined || mark.series >= values.length)
    return { x: place };
  return { x: place, series: values[mark.series] };
}

function scatterRows(
  answer: FrontxAnswer,
  rows: Row[],
  widget: Widget & { type: "scatter" }
): Row[] {
  const drawn = rows.filter(
    (row) => row[widget.x] != null && row[widget.y] != null
  );
  const { series } = widget;
  if (series === undefined) return drawn;

  return (answer.distinct[series] ?? []).flatMap((value) =>
    drawn.filter((row) => row[series] === value)
  );
}
