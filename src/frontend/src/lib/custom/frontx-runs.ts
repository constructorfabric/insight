import type {
  DashboardWidget,
  MetricResult,
  RunOptions,
  StatWidget,
} from "@/api/custom-client";
import { readsLastPeriod } from "@/lib/custom/board-range";
import { frontxAnswer, type FrontxAnswer } from "@/lib/custom/frontx-board";
import { rangeLabel, toRangeToken } from "@/lib/custom/time-range";

const NO_PERIODS = "The run answered rows without their periods.";

const MIDNIGHT = "T00:00:00Z";

export interface CellResults {
  drawn: MetricResult;
  previous?: MetricResult | null;
  periods?: MetricResult | null;
}

export function cellAnswer(
  widget: DashboardWidget,
  results: CellResults
): FrontxAnswer {
  const { body } = widget;
  const answer = (result: MetricResult) => frontxAnswer(result, body);
  if (body.type !== "stat") return answer(results.drawn);

  if (readsLastPeriod(widget)) {
    const periods = completePeriods(results.drawn);
    if (!periods) throw new Error(NO_PERIODS);
    const period = (row: unknown[] | undefined) =>
      answer({ ...results.drawn, rows: row ? [row] : [] });
    return {
      ...period(periods.at(-1)),
      ...(body.compare ? { previous: period(periods.at(-2)) } : {}),
      ...sparkline(periods, results.drawn, body),
    };
  }

  const { previous, periods } = results;
  const line = periods && completePeriods(periods);
  return {
    ...answer(results.drawn),
    ...(previous === undefined
      ? {}
      : { previous: previous && answer(previous) }),
    ...(periods && line ? sparkline(line, periods, body) : {}),
  };
}

const calendarDay = (instant: string) =>
  instant.endsWith(MIDNIGHT) ? instant.slice(0, -MIDNIGHT.length) : undefined;

export interface PeriodRows {
  options: RunOptions | undefined;
  note?: string;
}

export function lastPeriodRows(
  options: RunOptions | undefined,
  { periods = [] }: MetricResult
): PeriodRows {
  const last = periods.filter((period) => period.complete).at(-1);
  if (!last) return { options };

  const from = calendarDay(last.start);
  const to = calendarDay(last.end);
  if (from && to) {
    return { options: { ...options, range: toRangeToken({ from, to }) } };
  }

  // INVARIANT: a range token names whole days only, so the rows of an hour are the rows of the whole range.
  const range = options?.range ? rangeLabel(options.range) : "the range";
  return {
    options,
    note: `These rows cover all of ${range}. The card shows only the last complete hour.`,
  };
}

function sparkline(
  periods: unknown[][],
  result: MetricResult,
  widget: StatWidget
): Pick<FrontxAnswer, "sparkline"> {
  const at = result.columns.indexOf(widget.value);
  const values = periods.map((row) => {
    const value = row[at] == null ? Number.NaN : Number(row[at]);
    return Number.isFinite(value) ? value : null;
  });

  return values.some((value) => value !== null) ? { sparkline: values } : {};
}

// INVARIANT: the service lists periods only when each period has at most one row, so rows without periods cannot be read period by period.
function completePeriods({
  columns,
  rows,
  periods,
}: MetricResult): unknown[][] | undefined {
  if (rows.length === 0) return [];
  if (!periods) return undefined;

  const blank = columns.map(() => null);
  return periods
    .filter((period) => period.complete)
    .map(({ row }) => (row === null ? blank : rows[row]));
}
