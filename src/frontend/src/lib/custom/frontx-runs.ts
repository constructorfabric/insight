import type {
  DashboardWidget,
  MetricResult,
  RunPeriodRows,
  RunOptions,
  StatWidget,
} from "@/api/custom-client";
import {
  comparedChart,
  drawsSparkline,
  readsLastPeriod,
  type ComparedChart,
} from "@/lib/custom/board-range";
import {
  dashboardTableChoice,
  filterTableRows,
  sortTableRows,
} from "@/lib/custom/dashboard-table-url";
import { sparklineColumns } from "@/lib/custom/draws-bucket";
import {
  earlier,
  frontxAnswer,
  scalar,
  type FrontxAnswer,
} from "@/lib/custom/frontx-board";
import { rangeLabel, toRangeToken, type Grain } from "@/lib/custom/time-range";
import { formatUtcClock } from "@/lib/format";

const NO_PERIODS = "The run answered rows without their periods.";

const MIDNIGHT = "T00:00:00Z";

// INVARIANT: a FrontX sparkline holds at most 60 points.
const SPARKLINE_POINTS = 60;

export interface CellResults {
  drawn: MetricResult;
  previous?: MetricResult | null;
  periods?: MetricResult | null;
}

export function cellAnswer(
  widget: DashboardWidget,
  results: CellResults,
  grain?: Grain
): FrontxAnswer {
  const { body } = widget;
  const answer = (result: MetricResult) => frontxAnswer(result, body, widget);
  if (comparedChart(body)) {
    const before =
      results.previous && previousRows(results.drawn, results.previous, body);
    return {
      ...answer(results.drawn),
      ...(before && { previousRows: before }),
    };
  }
  if (body.type === "table")
    return withTableChoices(withTrends(answer(results.drawn), results, widget), widget);
  if (body.type !== "stat") return answer(results.drawn);

  if (readsLastPeriod(widget)) {
    const periods = completePeriods(results.drawn);
    if (!periods) throw new Error(NO_PERIODS);
    const period = (complete: CompletePeriod | undefined) =>
      answer({ ...results.drawn, rows: complete ? [complete.row] : [] });
    return {
      ...period(periods.at(-1)),
      ...(body.compare ? { previous: period(periods.at(-2)) } : {}),
      ...(drawsSparkline(widget)
        ? sparkline(periods, results.drawn, body, grain)
        : {}),
    };
  }

  const { previous, periods } = results;
  const line = drawsSparkline(widget) && periods && completePeriods(periods);
  return {
    ...answer(results.drawn),
    ...(previous === undefined
      ? {}
      : { previous: previous && answer(previous) }),
    ...(periods && line ? sparkline(line, periods, body, grain) : {}),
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

const PERIOD_NAMES: Record<Grain, { oneYear: string; years: string }> = {
  hour: { oneYear: "MMM d, HH:mm", years: "MMM d, yyyy, HH:mm" },
  day: { oneYear: "MMM d", years: "MMM d, yyyy" },
  week: { oneYear: "'Week of' MMM d", years: "'Week of' MMM d, yyyy" },
  month: { oneYear: "MMM yyyy", years: "MMM yyyy" },
};

function periodNames(starts: string[], grain: Grain = "day"): string[] {
  const years = new Set(starts.map((start) => start.slice(0, 4)));
  const pattern = PERIOD_NAMES[grain][years.size > 1 ? "years" : "oneYear"];
  return starts.map((start) => formatUtcClock(start, pattern));
}

function sparkline(
  periods: CompletePeriod[],
  result: MetricResult,
  widget: StatWidget,
  grain: Grain | undefined
): Pick<FrontxAnswer, "sparkline" | "sparkline_labels"> {
  const at = result.columns.indexOf(widget.value);
  const values = periods.map(({ row }) => numberOf(row[at]));
  if (values.every((value) => value === null)) return {};

  return {
    sparkline: values,
    sparkline_labels: periodNames(
      periods.map(({ start }) => start),
      grain
    ),
  };
}

const numberOf = (value: unknown): number | null => {
  const read = value == null ? Number.NaN : Number(value);
  return Number.isFinite(read) ? read : null;
};

// INVARIANT: the n-th period of the range lines up with the n-th period before it, and only two complete periods cover equal spans.
function previousRows(
  drawn: MetricResult,
  previous: MetricResult,
  chart: ComparedChart
): unknown[][] | undefined {
  const xAt = drawn.columns.indexOf(chart.x);
  const yAt = previous.columns.indexOf(chart.y);
  const before = previous.periods;
  const current = drawn.periods;
  if (!before || !current) return undefined;

  const placeOf = new Map(
    current.flatMap((period, place) =>
      period.row === null ? [] : [[period.row, place]]
    )
  );

  // INVARIANT: frontxAnswer draws the current rows in calendar order, so the period before follows the same order.
  return drawn.rows
    .map((row, index) => {
      const place = placeOf.get(index);
      const prior = place === undefined ? undefined : before[place];
      const compared =
        place !== undefined && current[place].complete && prior?.complete;
      const value =
        compared && prior.row !== null
          ? numberOf(previous.rows[prior.row][yAt])
          : null;
      return [row[xAt], value];
    })
    .toSorted((a, b) => earlier(a[0], b[0]));
}

interface CompletePeriod {
  start: string;
  row: unknown[];
}

function completePeriods({
  columns,
  rows,
  periods,
}: MetricResult): CompletePeriod[] | undefined {
  if (rows.length === 0) return [];
  if (!periods) return undefined;

  const blank = columns.map(() => null);
  return periods
    .filter((period) => period.complete)
    .map(({ start, row }) => ({
      start,
      row: row === null ? blank : rows[row],
    }));
}

type Trend = (number | null)[];

type KeyOf = (row: unknown[]) => string;

function keyOf(columns: string[], groups: string[]): KeyOf | undefined {
  const at = groups.map((group) => columns.indexOf(group));
  if (at.some((index) => index < 0)) return undefined;

  return (row) => JSON.stringify(at.map((index) => scalar(row[index])));
}

// INVARIANT: an Insight percent column holds 0 to 100, and a FrontX percent format reads a fraction.
function pointOf(value: unknown, percent: boolean): number | null {
  const amount = value == null ? Number.NaN : Number(value);
  if (!Number.isFinite(amount)) return null;
  return percent ? amount / 100 : amount;
}

export const rowsOfPeriods = ({
  periods,
  period_rows,
}: MetricResult): RunPeriodRows[] | undefined =>
  period_rows ??
  periods?.map(({ row, ...period }) => ({
    ...period,
    rows: row === null ? [] : [row],
  }));

function trendsByRow(
  series: MetricResult | null | undefined,
  widget: DashboardWidget,
  trended: string[]
): Map<string, Trend[]> {
  const trends = new Map<string, Trend[]>();
  const listed = series && rowsOfPeriods(series);
  const key = series && keyOf(series.columns, widget.groups ?? []);
  if (!series || !listed || series.reached_limit || !key) return trends;

  const shown = listed
    .filter((period) => period.complete)
    .slice(-SPARKLINE_POINTS);
  const valueAt = trended.map((column) => series.columns.indexOf(column));
  const percents = widget.percents ?? [];

  shown.forEach((period, position) => {
    for (const at of period.rows) {
      const row = series.rows[at];
      const lines =
        trends.get(key(row)) ??
        trended.map((): Trend => Array.from(shown, () => null));
      trends.set(key(row), lines);
      trended.forEach((column, index) => {
        lines[index][position] = pointOf(
          row[valueAt[index]],
          percents.includes(column)
        );
      });
    }
  });

  return trends;
}

// INVARIANT: each shown row of a table carries one trend per sparkline column after the answer's own columns, in the widget's order.
function withTrends(
  answer: FrontxAnswer,
  { periods }: CellResults,
  widget: DashboardWidget
): FrontxAnswer {
  const trended = sparklineColumns(widget.body);
  if (trended.length === 0) return answer;

  const trends = trendsByRow(periods, widget, trended);
  const key = keyOf(answer.columns, widget.groups ?? []);
  const none = trended.map(() => null);

  return {
    ...answer,
    shownRows: answer.shownRows.map((shown, index) => [
      ...shown,
      ...((key && trends.get(key(answer.rows[index]))) ?? none),
    ]),
  };
}

function withTableChoices(answer: FrontxAnswer, widget: DashboardWidget): FrontxAnswer {
  const chosen = dashboardTableChoice(widget.id);
  const filtered = filterTableRows(answer.shownRows, chosen.q);
  return {
    ...answer,
    shownRows: sortTableRows(filtered, answer.columns, chosen.sort),
  };
}
