import type { TableColumn, Widget } from "@/api/custom-client";

const BUCKET = "bucket";

export function valueColumns(y: string | string[]): string[] {
  return typeof y === "string" ? [y] : y;
}

export function tableColumnNames(column: TableColumn): string[] {
  if (typeof column === "string") return [column];
  if (column.show === "progress" && typeof column.of === "string")
    return [column.column, column.of];
  return [column.column];
}

export function drawnColumns(widget: Widget): string[] {
  return listed(widget).filter((column) => column !== undefined);
}

function listed(widget: Widget): (string | undefined)[] {
  switch (widget.type) {
    case "table":
      return widget.columns.flatMap(tableColumnNames);
    case "line":
    case "area":
    case "bar":
      return [widget.x, ...valueColumns(widget.y), widget.series];
    case "stat":
      return [widget.value];
    case "pie":
      return [widget.label, widget.value];
    case "heatmap":
      return [widget.x, widget.y, widget.value];
    case "funnel":
      return widget.stages;
    case "treemap":
      return [widget.label, widget.value, widget.group];
    case "scatter":
      return [widget.x, widget.y, widget.size, widget.series, widget.label];
    default:
      return [];
  }
}

export function sparklineColumns(widget: Widget): string[] {
  if (widget.type !== "table") return [];

  return widget.columns.flatMap((column) =>
    typeof column !== "string" && column.show === "sparkline"
      ? [column.column]
      : []
  );
}

export function drawsBucket(widget: Widget): boolean {
  return drawnColumns(widget).includes(BUCKET);
}
