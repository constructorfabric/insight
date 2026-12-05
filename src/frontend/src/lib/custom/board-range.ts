import type { DashboardWidget, RunOptions, Widget } from "@/api/custom-client";

import { drawsBucket, sparklineColumns } from "./draws-bucket";
import { isRangeToken, toInterval } from "./time-range";

export function selectedRange(
  offered: string[] | undefined,
  fallback: string | undefined,
  fromUrl: string | undefined
): string | undefined {
  if (!offered || offered.length === 0) return undefined;

  const usable = (token: string | undefined): token is string =>
    typeof token === "string" &&
    isRangeToken(token) &&
    (offered.includes(token) || toInterval(token) !== undefined);

  if (usable(fromUrl)) return fromUrl;
  if (usable(fallback)) return fallback;

  return offered[0];
}

export const ALL_TIME = "inf";

// INVARIANT: a run with a clock and no range returns one total row and no bucket column. So a bucket series on a board with no window asks for all time.
export function runOptions(
  widget: DashboardWidget,
  range: string | undefined
): RunOptions | undefined {
  if (!widget.clock) return undefined;

  const bucket = drawsBucket(widget.body);
  if (range) return { range, bucket };
  return bucket ? { range: ALL_TIME, bucket } : undefined;
}

const previousWindow = (
  options: RunOptions | undefined
): RunOptions | undefined =>
  options?.range !== undefined && options.range !== ALL_TIME
    ? { ...options, previous: true }
    : undefined;

// INVARIANT: the current renderer draws no period before on a chart, so it asks for the previous window of a compared stat only.
export function previousOptions(
  widget: Widget,
  options: RunOptions | undefined
): RunOptions | undefined {
  const compares = widget.type === "stat" && widget.compare !== undefined;

  return compares ? previousWindow(options) : undefined;
}

export type ComparedChart = Extract<
  Widget,
  { type: "line" | "bar" | "area" }
> & {
  y: string;
  compare: true;
};

export const comparedChart = (widget: Widget): widget is ComparedChart =>
  (widget.type === "line" || widget.type === "bar" || widget.type === "area") &&
  widget.compare === true;

export function readsLastPeriod({ body, clock }: DashboardWidget): boolean {
  return body.type === "stat" && body.value_of === "last_period" && !!clock;
}

export function drawsSparkline({ body, clock }: DashboardWidget): boolean {
  return body.type === "stat" && body.sparkline === true && !!clock;
}

export interface CellRuns {
  drawn: RunOptions | undefined;
  previous?: RunOptions;
  periods?: RunOptions;
}

export function cellRuns(
  widget: DashboardWidget,
  options: RunOptions | undefined
): CellRuns {
  const byPeriod =
    readsLastPeriod(widget) ||
    drawsSparkline(widget) ||
    sparklineColumns(widget.body).length > 0;
  const periods =
    byPeriod && widget.clock
      ? { range: options?.range ?? ALL_TIME, bucket: true }
      : undefined;
  if (readsLastPeriod(widget)) return { drawn: periods };

  const previous = comparedChart(widget.body)
    ? previousWindow(options)
    : previousOptions(widget.body, options);
  return { drawn: options, previous, periods };
}
