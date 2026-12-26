import { useState } from "react";
import { useViewer } from "@/auth";
import { pageKey, rememberChoice, usePagePath } from "@/lib/portal/portal-choices";
import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { X } from "lucide-react";

import type { DateRange } from "@/api/period-to-date-range";
import { MetricsComparePicker } from "@/components/portal/metrics-compare-picker";
import { MetricsCompareTable } from "@/components/portal/metrics-compare-table";
import { MetricsDownloadMenu } from "@/components/portal/metrics-download-menu";
import {
  MetricsTable,
  type MetricsSort,
} from "@/components/portal/metrics-table";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import type { MembersGridMember } from "@/components/widgets/dashboard/members-grid";
import { Button } from "@gears-frontx/ui-kit";
import type { NormalizedMetricResult } from "@/lib/metrics/collection";
import { normalizePersonId } from "@/lib/metrics/entity";
import {
  compareTeams,
  rolesById,
  keysWithData,
  teamsById,
  metricGroups,
  metricsRows,
  sortRows,
} from "@/lib/portal/metrics-view";
import {
  metricsViewFilename,
  metricsViewMatrix,
} from "@/lib/portal/metrics-view-export";
import { usePickTeam } from "@/lib/portal/portal-nav";
import { searchForOtherTeam, searchKeptOnPath } from "@/lib/portal/portal-page-search";
import { filledPath, linkTo } from "@/lib/portal/portal-routes";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { formatSortParam, parseSortParam } from "@/lib/portal/sort-param";
import { useVisibilityPolicy } from "@/queries/identity-me";
import type { PersonalMetricDefinition } from "@/lib/portal/personal-metrics";
import type { IdentityPerson } from "@/types/insight";

import { EmptyNote } from "./empty-note";
import { LEAVE_TEAM_TIME } from "./leave-team-time";

function sortFromParam(raw: string | undefined): MetricsSort | null {
  const sort = parseSortParam(raw);
  return sort && { key: sort.key, direction: sort.descending ? "descending" : "ascending" };
}

function nextSort(current: MetricsSort | null, key: string): MetricsSort | null {
  if (current?.key !== key) return { key, direction: "descending" };
  if (current.direction === "descending") return { key, direction: "ascending" };
  return null;
}

export function PeopleBody({
  pivot,
  people,
  members,
  metricKeys,
  byKey,
  personal,
  personalPending,
  personalFailed,
  loading,
  range,
  onCompareTeam,
}: {
  pivot: IdentityPerson | null;
  people: ReadonlyArray<{ person_id: string; display_name?: string | null }>;
  members: MembersGridMember[];
  metricKeys: readonly string[];
  byKey: Map<string, NormalizedMetricResult>;
  personal: ReadonlyMap<string, PersonalMetricDefinition>;
  personalPending: ReadonlySet<string>;
  personalFailed: ReadonlySet<string>;
  loading: boolean;
  range: DateRange;
  onCompareTeam: (teamId: string) => void;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { isFlat } = useVisibilityPolicy();
  const search = usePortalSearch();
  const { compare: compareParam, sort: sortParam } = search;
  const setSearch = useSetPortalSearch();
  const { personId } = useViewer();
  const pickTeam = usePickTeam();
  const path = usePagePath();
  const setComparing = (ids: string[] | null) => {
    const value = ids?.length ? ids.join(",") : undefined;
    setSearch({ ...LEAVE_TEAM_TIME, compare: value });
    rememberChoice(personId, "compare", value, pageKey(path));
  };
  const sort = sortFromParam(sortParam);
  const setSort = (next: MetricsSort | null) => {
    const value =
      next === null
        ? undefined
        : formatSortParam({ key: next.key, descending: next.direction === "descending" });
    setSearch({ sort: value }, { replace: true });
    rememberChoice(personId, "sort", value, pageKey(path));
  };
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(
    () => new Set(pivot ? [normalizePersonId(pivot.person_id)] : []),
  );
  const teams = compareTeams(pivot);
  const roles = rolesById(pivot);
  const personTeams = teamsById(pivot);
  const allManagers = teams.map((team) => team.id);
  const allExpanded = allManagers.every((id) => expanded.has(id));

  const byId = new Map(members.map((member) => [member.entityId, member]));
  const compared = (compareParam?.split(",") ?? []).flatMap((id) => {
    const member = byId.get(id);
    return member ? [member] : [];
  });
  const comparing = compared.length > 0;
  const inView = comparing ? compared : members;
  const inViewIds = inView.map((member) => member.entityId);
  const withData = new Set(keysWithData(metricKeys, byKey, inViewIds));
  const columns = metricKeys.filter(
    (key) => withData.has(key) || personalFailed.has(key) || personalPending.has(key),
  );
  const shown = columns.filter((key) => !personalPending.has(key));
  const shownSort = sort && columns.includes(sort.key) ? sort : null;

  const toggle = (entityId: string) =>
    setExpanded((current) => {
      const next = new Set(current);
      if (!next.delete(entityId)) next.add(entityId);
      return next;
    });

  const rows = shownSort
    ? sortRows(metricsRows(null, people, expanded), shownSort.key, shownSort.direction, byKey)
    : metricsRows(pivot, people, expanded);

  return (
    <section className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-3">
        <p className="text-sm text-muted-foreground">
          {comparing
            ? comparingNote(t, compared)
            : t("metrics_view.people_count", { count: inView.length })}
        </p>
        {allManagers.length > 0 && !shownSort && !comparing ? (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => setExpanded(new Set(allExpanded ? [] : allManagers))}
          >
            {allExpanded ? t("metrics_view.collapse_all") : t("metrics_view.expand_all")}
          </Button>
        ) : null}
        <div className="ms-auto flex items-center gap-2">
          {comparing ? (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              icon={<X />}
              onClick={() => setComparing(null)}
            >
              {t("metrics_view.exit_compare")}
            </Button>
          ) : null}
          <MetricsComparePicker
            people={members}
            teams={teams}
            picked={compared.map((member) => member.entityId)}
            onCompare={setComparing}
            onCompareTeam={onCompareTeam}
          />
          <MetricsDownloadMenu
            matrix={() =>
              metricsViewMatrix({
                people: comparing ? compared : rows,
                keys: columns,
                byKey,
                roles,
                range,
              })
            }
            filename={(extension) => metricsViewFilename(range, extension)}
            disabled={metricKeys.length === 0 || loading || personalPending.size > 0}
          />
        </div>
      </div>
      {metricKeys.length === 0 ? (
        <EmptyNote text={t("metrics_view.no_metrics")} />
      ) : loading ? (
        <CenteredSpinner className="min-h-[40vh]" />
      ) : comparing ? (
        <MetricsCompareTable
          people={compared}
          keys={shown}
          byKey={byKey}
          roles={roles}
          teams={personTeams}
          personal={personal}
          range={range}
        />
      ) : (
        <MetricsTable
          rows={rows}
          groups={metricGroups(columns)}
          byKey={byKey}
          personal={personal}
          failed={personalFailed}
          pending={personalPending}
          range={range}
          roles={roles}
          sort={shownSort}
          onSort={(key) => setSort(nextSort(sort, key))}
          onToggle={toggle}
          onScope={(entityId) => {
            pickTeam(entityId);
            const target = {
              zone: "people" as const,
              person: isFlat ? undefined : entityId,
              item: "metrics",
            };
            void navigate({
              ...linkTo(target),
              search: searchKeptOnPath(
                filledPath(target),
                searchForOtherTeam(search),
                personId,
              ),
            });
          }}
        />
      )}
    </section>
  );
}

function comparingNote(t: TFunction, compared: readonly MembersGridMember[]): string {
  const [first, second] = compared;
  if (compared.length === 2 && first && second) {
    return t("metrics_view.comparing_two", { first: first.displayName, second: second.displayName });
  }
  return t("metrics_view.comparing", { count: compared.length });
}
