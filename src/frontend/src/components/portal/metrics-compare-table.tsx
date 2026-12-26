import { Link } from "@tanstack/react-router";
import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

import type { DateRange } from "@/api/period-to-date-range";
import { MetricCell, MetricInfo } from "@/components/portal/metrics-table";
import {
  PersonalRecordsDialog,
  type PersonalRecordsTarget,
} from "@/components/portal/personal-records-dialog";
import type { MembersGridMember } from "@/components/widgets/dashboard/members-grid";
import { LOCALE } from "@/config/constants";
import { finiteValue, type NormalizedMetricResult } from "@/lib/metrics/collection";
import {
  compareWithBest,
  formatChange,
  groupByTeam,
  sharedTeam,
} from "@/lib/portal/metrics-compare";
import { aboutMetric, directionNote, type PersonTeam } from "@/lib/portal/metrics-view";
import { linkTo } from "@/lib/portal/portal-routes";
import type { PersonalMetricDefinition } from "@/lib/portal/personal-metrics";
import { cn } from "@/lib/utils";

const STICKY_START = "sticky start-0 z-10";
const HEAD_CELL = "sticky z-10 border-b bg-muted px-3 py-2 text-start align-top font-medium";
const TEAM_ROW_CELL = "sticky top-0 z-10 h-8 border-b bg-muted";
const BODY_CELL = "border-b px-3 py-2 text-start whitespace-nowrap tabular-nums";
const MUTED_LINE = "block text-xs font-normal text-muted-foreground";
const SIDE_BY_SIDE = "inline-flex items-baseline gap-1.5";
const NAME_LIST = new Intl.ListFormat(LOCALE, { type: "conjunction" });
const NO_PERSONAL: ReadonlyMap<string, PersonalMetricDefinition> = new Map();

type Person = MembersGridMember;
type Open = (person: Person, value: string) => void;

export function MetricsCompareTable({
  people,
  keys,
  byKey,
  roles,
  teams,
  personal = NO_PERSONAL,
  range,
}: {
  people: readonly Person[];
  keys: readonly string[];
  byKey: ReadonlyMap<string, NormalizedMetricResult>;
  roles: ReadonlyMap<string, string>;
  teams: ReadonlyMap<string, PersonTeam>;
  personal?: ReadonlyMap<string, PersonalMetricDefinition>;
  range?: DateRange;
}) {
  const { t } = useTranslation();
  const [records, setRecords] = useState<PersonalRecordsTarget | null>(null);
  const opener = (key: string): Open | undefined => {
    const metric = personal.get(key);
    if (!metric || !range) return undefined;
    return (person, value) =>
      setRecords({ metric, personId: person.entityId, personName: person.displayName, value });
  };
  const many = people.length >= 3;
  const shared = sharedTeam(
    people.map((person) => person.entityId),
    teams,
  );
  const groups = many && !shared ? groupByTeam(people, teams) : [];
  const grouped = groups.length >= 2;
  const columns = grouped ? groups.flatMap((group) => group.members) : people;
  const headTop = grouped ? "top-8" : "top-0";
  const teamName = (team: PersonTeam) => t("people.team_possessive", { name: team.name });

  const headerNote = (person: Person) => {
    const team = many || shared ? undefined : teams.get(person.entityId);
    return [roles.get(person.entityId), team ? teamName(team) : undefined]
      .filter(Boolean)
      .join(" · ");
  };

  return (
    <div className="flex flex-col gap-2">
      {shared ? <p className="text-sm text-muted-foreground">{teamName(shared)}</p> : null}
      <div className="max-h-[75svh] overflow-auto rounded-lg border bg-card">
        <table className="w-full border-separate border-spacing-0 text-sm">
          <caption className="sr-only">{t("metrics_view.compare_caption")}</caption>
          <thead>
            {grouped ? (
              <tr>
                <td className={cn(TEAM_ROW_CELL, STICKY_START, "z-20")} />
                {groups.map((group) =>
                  group.team ? (
                    <th
                      key={group.team.id}
                      scope="colgroup"
                      colSpan={group.members.length}
                      className={cn(
                        TEAM_ROW_CELL,
                        "border-s border-s-card bg-secondary px-3 text-start text-xs font-medium",
                      )}
                    >
                      {teamName(group.team)}
                    </th>
                  ) : (
                    <td key="no-team" colSpan={group.members.length} className={TEAM_ROW_CELL} />
                  ),
                )}
              </tr>
            ) : null}
            <tr>
              <th scope="col" className={cn(HEAD_CELL, STICKY_START, headTop, "z-20 min-w-44")}>
                {t("metrics_view.metric")}
              </th>
              {columns.map((person) => {
                const note = headerNote(person);
                return (
                  <th key={person.entityId} scope="col" className={cn(HEAD_CELL, headTop)}>
                    <Link
                      {...linkTo({ zone: "person", person: person.entityId })}
                      search
                      className="hover:underline"
                    >
                      {person.displayName}
                    </Link>
                    {note ? <span className={MUTED_LINE}>{note}</span> : null}
                  </th>
                );
              })}
            </tr>
          </thead>
          <tbody>
            {keys.flatMap((key) => {
              const result = byKey.get(key);
              if (!result) return [];

              const values = columns.map((person) => finiteValue(result, person.entityId));
              const about = aboutMetric(personal.get(key), result);
              return [
                <tr key={key} className="hover:bg-muted/50">
                  <th
                    scope="row"
                    className={cn(STICKY_START, "border-b bg-card px-3 py-2 text-start font-normal")}
                  >
                    <span className="inline-flex items-center gap-1">
                      {result.label}
                      {about ? <MetricInfo metric={about} align="start" /> : null}
                    </span>
                    <span className={MUTED_LINE}>{directionNote(result)}</span>
                  </th>
                  <BestCells
                    metricKey={key}
                    byKey={byKey}
                    result={result}
                    people={columns}
                    values={values}
                    onOpen={opener(key)}
                  />
                </tr>,
              ];
            })}
          </tbody>
        </table>
      </div>
      {range ? (
        <PersonalRecordsDialog
          target={records}
          range={range}
          onClose={() => setRecords(null)}
        />
      ) : null}
    </div>
  );
}

interface CellsProps {
  metricKey: string;
  byKey: ReadonlyMap<string, NormalizedMetricResult>;
  result: NormalizedMetricResult;
  people: readonly Person[];
  values: ReadonlyArray<number | null>;
  onOpen?: Open;
}

function BestCells({ metricKey, byKey, result, people, values, onOpen }: CellsProps) {
  const { t } = useTranslation();
  const cells = compareWithBest(values, result);
  const bestName = NAME_LIST.format(
    people.filter((_, index) => cells[index]!.best).map((person) => firstName(person.displayName)),
  );

  return people.map((person, index) => {
    const cell = cells[index]!;
    const value = (
      <ShownValue metricKey={metricKey} byKey={byKey} person={person} onOpen={onOpen} />
    );

    return (
      <td key={person.entityId} className={BODY_CELL}>
        {cell.best ? (
          <Chip better>
            {value} <ChipNote>{t("metrics_view.best")}</ChipNote>
          </Chip>
        ) : cell.delta != null && cell.base != null ? (
          <Chip better={false}>
            {value}{" "}
            <ChipNote>
              {t("metrics_view.versus", {
                delta: formatChange(cell.delta, cell.base, result),
                name: bestName,
              })}
            </ChipNote>
          </Chip>
        ) : (
          value
        )}
      </td>
    );
  });
}

function ShownValue({
  metricKey,
  byKey,
  person,
  onOpen,
}: {
  metricKey: string;
  byKey: ReadonlyMap<string, NormalizedMetricResult>;
  person: Person;
  onOpen?: Open;
}) {
  return (
    <MetricCell
      metricKey={metricKey}
      byKey={byKey}
      entityId={person.entityId}
      personName={person.displayName}
      withUnit
      onOpen={onOpen ? (value) => onOpen(person, value) : undefined}
    />
  );
}

function Chip({ better, children }: { better: boolean; children: ReactNode }) {
  return (
    <span
      className={cn(
        SIDE_BY_SIDE,
        "rounded-md px-2 py-0.5 font-semibold",
        better ? "bg-success/15 text-success" : "bg-destructive/15 text-destructive",
      )}
    >
      {children}
    </span>
  );
}

function ChipNote({ children }: { children: ReactNode }) {
  return <span className="text-xs font-normal">{children}</span>;
}

function firstName(displayName: string): string {
  return displayName.trim().split(/\s+/)[0] ?? displayName;
}
