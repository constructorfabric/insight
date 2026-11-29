import { useTranslation } from "react-i18next";

import { formatMetricValue } from "@/lib/format";
import type { NormalizedMetricResult } from "@/lib/metrics/collection";
import { compareOverTime, formatChange } from "@/lib/portal/metrics-compare";
import {
  formatPeriodRange,
  NO_TEAM_VALUES,
  teamSum,
  teamValue,
  type TeamTimePeriods,
  type TeamValues,
} from "@/lib/portal/metrics-team-time";
import { computationWord, directionNote } from "@/lib/portal/metrics-view";
import {
  CALCULATION_LABEL,
  type PersonalMetricDefinition,
} from "@/lib/portal/personal-metrics";
import {
  combinedColumn,
  combinedFigureBy,
  type CombinedColumn,
} from "@/lib/portal/metrics-view-combined";
import { cn } from "@/lib/utils";

const HEAD_CELL = "sticky top-0 z-10 border-b bg-muted px-3 py-2 text-start font-medium";
const BODY_CELL = "border-b px-3 py-2 text-start whitespace-nowrap tabular-nums";
const NO_VALUE = "—";
const NO_PERSONAL: ReadonlyMap<string, PersonalMetricDefinition> = new Map();

export function MetricsTeamTimeTable({
  keys,
  after,
  before,
  memberIds,
  periods,
  afterTeam = NO_TEAM_VALUES,
  beforeTeam = NO_TEAM_VALUES,
  personal = NO_PERSONAL,
}: {
  keys: readonly string[];
  after: ReadonlyMap<string, NormalizedMetricResult>;
  before: ReadonlyMap<string, NormalizedMetricResult>;
  memberIds: readonly string[];
  periods: TeamTimePeriods;
  afterTeam?: TeamValues;
  beforeTeam?: TeamValues;
  personal?: ReadonlyMap<string, PersonalMetricDefinition>;
}) {
  const { t } = useTranslation();

  return (
    <div className="max-h-[75svh] overflow-auto rounded-lg border bg-card">
      <table className="w-full border-separate border-spacing-0 text-sm">
        <caption className="sr-only">{t("metrics_view.team_time_caption")}</caption>
        <thead>
          <tr>
            <th scope="col" className={cn(HEAD_CELL, "min-w-44")}>
              {t("metrics_view.metric")}
            </th>
            <th scope="col" className={HEAD_CELL}>
              {t("metrics_view.after", { range: formatPeriodRange(periods.after) })}
            </th>
            <th scope="col" className={HEAD_CELL}>
              {t("metrics_view.before", { range: formatPeriodRange(periods.before) })}
            </th>
          </tr>
        </thead>
        <tbody>
          {keys.flatMap((key) => {
            const afterResult = after.get(key);
            const beforeResult = before.get(key);
            const result = afterResult ?? beforeResult;
            if (!result) return [];

            const column = combinedColumn(key);
            const afterValue = afterResult
              ? teamValue(key, afterResult, memberIds, afterTeam)
              : null;
            const beforeValue = beforeResult
              ? teamValue(key, beforeResult, memberIds, beforeTeam)
              : null;
            const change = column ? null : compareOverTime(afterValue, beforeValue, result);
            const total = (
              value: number | null,
              byKey: ReadonlyMap<string, NormalizedMetricResult>,
            ) =>
              column ? (
                <CombinedTotal column={column} byKey={byKey} memberIds={memberIds} />
              ) : (
                <TeamValue value={value} result={result} />
              );

            return [
              <tr key={key} className="hover:bg-muted/50">
                <th scope="row" className="border-b px-3 py-2 text-start font-normal">
                  {result.label}
                  <MetricNote result={result} definition={personal.get(key)} />
                </th>
                <td className={BODY_CELL}>
                  {total(afterValue, after)}
                  {change ? (
                    <>
                      {" "}
                      <span
                        className={cn(
                          "ms-1 text-xs",
                          change.better === true
                            ? "text-success"
                            : change.better === false
                              ? "text-destructive"
                              : "text-muted-foreground",
                        )}
                      >
                        {formatChange(change.delta, change.base, result)}
                      </span>
                    </>
                  ) : null}
                </td>
                <td className={BODY_CELL}>{total(beforeValue, before)}</td>
              </tr>,
            ];
          })}
        </tbody>
      </table>
    </div>
  );
}

function MetricNote({
  result,
  definition,
}: {
  result: NormalizedMetricResult;
  definition?: PersonalMetricDefinition;
}) {
  if (result.direction === "neutral") {
    const word = definition
      ? CALCULATION_LABEL[definition.calculation]
      : computationWord(result);
    return <span className="text-xs text-muted-foreground">{` · ${word}`}</span>;
  }
  return <span>{` · ${directionNote(result)}`}</span>;
}

function TeamValue({ value, result }: { value: number | null; result: NormalizedMetricResult }) {
  if (value == null) return <span className="text-muted-foreground">{NO_VALUE}</span>;
  return <>{formatMetricValue(value, result.format, result.unit)}</>;
}

function CombinedTotal({
  column,
  byKey,
  memberIds,
}: {
  column: CombinedColumn;
  byKey: ReadonlyMap<string, NormalizedMetricResult>;
  memberIds: readonly string[];
}) {
  const figure = combinedFigureBy(column, byKey, (part) => teamSum(part, memberIds));
  if (figure == null) return <span className="text-muted-foreground">{NO_VALUE}</span>;
  return <>{`${figure} ${column.unit}`}</>;
}
