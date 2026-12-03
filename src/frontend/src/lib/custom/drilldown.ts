import {
  CustomApiError,
  type DrilldownColumn,
  type DrilldownPoint,
  type DrilldownRow,
  type Widget,
} from "@/api/custom-client";
import type { MetricEvidenceRow } from "@/api/metric-drilldown-client";
import { durationText } from "@/lib/custom/duration";

const URL_CELL = /^https?:\/\/\S+$/;

const DAY_START = /^(\d{4}-\d{2}-\d{2})[ T]00:00(:00(\.0+)?)?(Z|[+-]00:?00)?$/;

export const POINT_ROLES: readonly (keyof DrilldownPoint)[] = [
  "x",
  "y",
  "label",
  "group",
  "series",
];

const ROUNDED = new Intl.NumberFormat("en", {
  maximumFractionDigits: 2,
  useGrouping: false,
  signDisplay: "negative",
});

export function drawable(
  row: DrilldownRow,
  columns: readonly DrilldownColumn[]
): MetricEvidenceRow {
  const values: Record<string, unknown> = { ...row.values };
  const links: Record<string, string> = {};
  for (const column of columns) {
    const value = values[column.key];
    if (column.type === "number" && value != null) {
      values[column.key] = drawnNumber(value, column);
    }
    if (typeof value === "string" && URL_CELL.test(value)) {
      links[column.key] = value;
    }
  }
  const linked = recordColumn(columns);
  if (row.link && linked && !links[linked.key]) {
    links[linked.key] = row.link;
  }
  return { values, links };
}

function recordColumn(
  columns: readonly DrilldownColumn[]
): DrilldownColumn | undefined {
  return columns.find((column) => column.type === "string") ?? columns[0];
}

function drawnNumber(value: unknown, column: DrilldownColumn): unknown {
  if (column.unit && typeof value === "number") {
    return durationText(value, column.unit);
  }

  const fraction = typeof value === "number" && !Number.isInteger(value);
  const shown = fraction && !column.exact ? ROUNDED.format(value) : value;

  return column.percent ? `${String(shown)}%` : shown;
}

export function refusedForRebuiltSource(error: unknown): boolean {
  return (
    error instanceof CustomApiError &&
    JSON.stringify(error.body ?? null).includes("SOURCE_REBUILT")
  );
}

export function pointText(point: DrilldownPoint, widget: Widget): string {
  return POINT_ROLES.filter((role) => role in point)
    .map(
      (role) => `${columnOf(widget, role) ?? role} is ${valueText(point[role])}`
    )
    .join(" and ");
}

function columnOf(
  widget: Widget,
  role: keyof DrilldownPoint
): string | undefined {
  const named: unknown = (
    widget as Partial<Record<keyof DrilldownPoint, unknown>>
  )[role];
  return typeof named === "string" ? named : undefined;
}

function valueText(value: unknown): string {
  if (value == null) return "empty";
  const text = String(value);
  return DAY_START.exec(text)?.[1] ?? text;
}
