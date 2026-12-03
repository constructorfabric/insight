import type { DashboardWidget, RunOptions, Widget } from "@/api/custom-client";

import { drawsBucket } from "./draws-bucket";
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

export function previousOptions(
  widget: Widget,
  options: RunOptions | undefined
): RunOptions | undefined {
  const bounded = options?.range !== undefined && options.range !== ALL_TIME;
  const compares = widget.type === "stat" && widget.compare !== undefined;

  return bounded && compares ? { ...options, previous: true } : undefined;
}

export function readsLastPeriod({ body, clock }: DashboardWidget): boolean {
  return body.type === "stat" && body.value_of === "last_period" && !!clock;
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
  const periods =
    widget.body.type === "stat" && widget.clock
      ? { range: options?.range ?? ALL_TIME, bucket: true }
      : undefined;
  if (readsLastPeriod(widget)) return { drawn: periods };

  return {
    drawn: options,
    previous: previousOptions(widget.body, options),
    periods,
  };
}
