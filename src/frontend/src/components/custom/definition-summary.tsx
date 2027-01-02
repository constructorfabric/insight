import { Fragment, type ReactNode } from "react";
import { Link } from "@tanstack/react-router";

import type {
  MetricDefinition,
  MetricRead,
  TableColumn,
  Widget,
} from "@/api/custom-client";
import { MetricName } from "@/components/custom/metric-name";
import { Badge } from "@gears-frontx/ui-kit";
import { searchForOtherTable } from "@/lib/portal/portal-page-search";
import { TEXT_BODY, TEXT_LABEL } from "@/lib/type-scale";
import { valueColumns } from "@/lib/custom/draws-bucket";
import { detailMetrics } from "@/lib/custom/drilldown";
import { metricSource } from "@/lib/custom/metric-source";
import { formatLevel } from "@/lib/format";
import { cn } from "@/lib/utils";

function source(read: MetricRead): string {
  if (read.field !== undefined) return read.field;
  if (read.json !== undefined) {
    return read.column ? `${read.column}.${read.json}` : read.json;
  }

  return read.column ?? "";
}

function reads(field: MetricDefinition["fields"][number]): string {
  const read = source(field);
  const agg =
    field.agg === "percentile" && field.p !== undefined
      ? `p${formatLevel(field.p)}`
      : field.agg;
  const applied = agg ? `${agg}(${read})` : read;

  return `${applied} as ${field.as_name}`;
}

export function MetricSummary({
  definition,
}: {
  definition: MetricDefinition;
}) {
  const grouped = definition.group_by ?? [];
  const filters = definition.filters ?? [];

  const read = metricSource(definition);

  return (
    <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1.5">
      <Row label={read.label}>
        <code className="font-mono">{read.named}</code>
      </Row>
      <Row label="Fields">
        <span className="font-mono">
          {definition.fields.map(reads).join(", ")}
        </span>
      </Row>
      {grouped.length ? (
        <Row label="Grouped by">
          <span className="font-mono">{grouped.join(", ")}</span>
        </Row>
      ) : null}
      {filters.length ? (
        <Row label="Filtered">
          <span className="font-mono">
            {filters
              .map((f) => `${source(f)} ${f.op} ${String(f.value)}`)
              .join(", ")}
          </span>
        </Row>
      ) : null}
      {definition.order_by ? (
        <Row label="Ordered by">
          <span className="font-mono">
            {definition.order_by.field} {definition.order_by.direction ?? "asc"}
          </span>
        </Row>
      ) : null}
      {definition.limit ? (
        <Row label="Limit">
          <span className="font-mono">{definition.limit}</span>
        </Row>
      ) : null}
    </dl>
  );
}

function drawnLabel(widget: Widget): string {
  switch (widget.type) {
    case "table":
      return "Columns";
    case "stat":
      return "Value";
    case "pie":
      return "Slices";
    case "heatmap":
      return "Cells";
    case "funnel":
      return "Stages";
    case "treemap":
      return "Tiles";
    case "scatter":
      return "Points";
    case "line":
    case "area":
    case "bar":
      return "Axes";
  }
}

function tableColumnText(column: TableColumn): string {
  if (typeof column === "string") return column;
  if (column.show === "sparkline") return `${column.column} as a sparkline`;
  return `${column.column} as progress of ${column.of}`;
}

const parts = (named: [string, string | undefined][]) =>
  named
    .flatMap(([name, value]) => (value ? [`${name} ${value}`] : []))
    .join(" · ");

function drawn(widget: Widget): string {
  switch (widget.type) {
    case "table":
      return widget.columns.map(tableColumnText).join(", ");
    case "stat":
      return widget.label ? `${widget.value} as ${widget.label}` : widget.value;
    case "pie":
      return `${widget.label} by ${widget.value}`;
    case "heatmap":
      return parts([
        ["x", widget.x],
        ["y", widget.y],
        ["value", widget.value],
      ]);
    case "funnel":
      return widget.stages.join(", ");
    case "treemap":
      return parts([
        ["label", widget.label],
        ["value", widget.value],
        ["group", widget.group],
      ]);
    case "scatter":
      return parts([
        ["x", widget.x],
        ["y", widget.y],
        ["size", widget.size],
        ["series", widget.series],
        ["label", widget.label],
      ]);
    case "line":
    case "area":
    case "bar":
      return parts([
        ["x", widget.x],
        ["y", valueColumns(widget.y).join(", ")],
        ["series", widget.series],
      ]);
  }
}

export function WidgetSummary({
  widget,
  linkMetric = true,
}: {
  widget: Widget;
  linkMetric?: boolean;
}) {
  const details = detailMetrics(widget);

  return (
    <div className="flex flex-col gap-2">
      <Badge variant="secondary" className="w-fit font-mono">
        {widget.type}
      </Badge>
      <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1.5">
        <Row label="Metric">
          {linkMetric ? (
            <Link
              to="/dashboards/metrics/$name"
              params={{ name: widget.metric }}
              search={searchForOtherTable}
              className="underline decoration-dotted underline-offset-4"
            >
              <MetricName id={widget.metric} />
            </Link>
          ) : (
            <MetricName id={widget.metric} />
          )}
        </Row>
        {details.length > 0 ? (
          <Row label="Rows behind it">
            {details.map((id, index) => (
              <Fragment key={id}>
                {index > 0 ? ", " : null}
                <MetricName id={id} />
              </Fragment>
            ))}
          </Row>
        ) : null}
        <Row label={drawnLabel(widget)}>
          <span className="font-mono">{drawn(widget)}</span>
        </Row>
      </dl>
    </div>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className={TEXT_LABEL}>{label}</dt>
      <dd className={cn(TEXT_BODY, "min-w-0 break-words")}>{children}</dd>
    </>
  );
}
