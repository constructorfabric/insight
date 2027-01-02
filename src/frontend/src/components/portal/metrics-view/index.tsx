import { useEffect, useMemo, type SetStateAction } from "react";
import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Columns3 } from "lucide-react";

import { localToday } from "@/api/period-to-date-range";
import { orgScopeGate } from "@/components/portal/org-scope-gate";
import {
  ReportMetricPicker,
  type OfferedReportMetric,
} from "@/components/portal/report-builder-metrics";
import type { MembersGridMember } from "@/components/widgets/dashboard/members-grid";
import {
  Button,
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@gears-frontx/ui-kit";
import { usePortalPeriod } from "@/hooks/use-portal-period";
import { personDisplayName } from "@/lib/identities/person-display";
import { offeredMetricFilter } from "@/lib/insight/groups";
import { flattenSubordinates } from "@/lib/insight/identity-tree";
import { normalizePersonId } from "@/lib/metrics/entity";
import { usePageTitle } from "@/lib/portal/document-title-frame";
import {
  DEFAULT_TEAM_TIME_WEEKS,
  resolveChangeDate,
  teamTimePeriods,
} from "@/lib/portal/metrics-team-time";
import {
  compareTeams,
  defaultMetricKeys,
  defaultMetricOrder,
  metricsViewCatalog,
  orderMetricKeys,
} from "@/lib/portal/metrics-view";
import {
  requestedMetricKeys,
  withCombinedColumns,
  withCombinedResults,
} from "@/lib/portal/metrics-view-combined";
import { useViewer } from "@/auth";
import { useSetPageChoice } from "@/lib/portal/use-set-page-choice";
import { usePickTeam } from "@/lib/portal/portal-nav";
import { searchForOtherTeam } from "@/lib/portal/portal-page-search";
import { storedSearchForPath } from "@/lib/portal/portal-choices";
import {
  usePortalSearch,
  useSetPortalSearch,
  validatePortalSearch,
} from "@/lib/portal/portal-search";
import { filledPath, linkTo, type NavTarget } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useOrgScope } from "@/lib/portal/use-org-scope";
import { useVisibilityPolicy } from "@/queries/identity-me";
import type { PersonalMetricDefinition } from "@/lib/portal/personal-metrics";
import { byFamily } from "@/lib/reports/families";
import { useMetricDefinitionsResponse } from "@/queries/metric-definitions";
import {
  useMetricsViewData,
  usePersonalMetricDefinitions,
} from "@/queries/metrics-view";

import { LEAVE_TEAM_TIME } from "./leave-team-time";
import { PaneToggle } from "./pane-toggle";
import { PeopleBody } from "./people-body";
import { ScopeChip } from "./scope-chip";
import { TeamTimeBody } from "./team-time-body";

const TEST_ID = "page-people-metrics";
const NO_KEYS: string[] = [];
const NO_IDS: string[] = [];
const NO_PERSONAL: readonly PersonalMetricDefinition[] = [];

function comparedNames(
  compareParam: string,
  members: readonly MembersGridMember[],
): string[] {
  const byId = new Map(
    members.map((member) => [member.entityId, member.displayName]),
  );
  const names: string[] = [];
  for (const id of compareParam.split(",")) {
    const name = byId.get(id);
    if (name) names.push(name);
  }
  return names;
}

export function MetricsView() {
  const { t } = useTranslation();
  const { dateRange } = usePortalPeriod();
  const orgScope = useOrgScope();
  const definitions = useMetricDefinitionsResponse();
  const personalCatalog = usePersonalMetricDefinitions();
  const personalDefinitions = personalCatalog.data ?? NO_PERSONAL;
  const showPlanned = usePortalShowPlanned();

  const catalog = useMemo(
    () =>
      withCombinedColumns(
        metricsViewCatalog(
          [...(definitions.data?.metrics ?? []), ...personalDefinitions],
          offeredMetricFilter(showPlanned),
        ),
      ),
    [definitions.data, personalDefinitions, showPlanned],
  );
  const personalByKey = useMemo(
    () => new Map(personalDefinitions.map((metric) => [metric.metric_key, metric])),
    [personalDefinitions],
  );
  const catalogKeys = useMemo(
    () => catalog.map((metric) => metric.metric_key),
    [catalog],
  );
  const families = useMemo(
    () =>
      byFamily<OfferedReportMetric>(
        catalog.map((metric) => ({ ...metric, reason: null })),
      ),
    [catalog],
  );

  const {
    metrics: metricsParam,
    compare: compareParam,
    change: changeParam,
    weeks: weeksParam,
  } = usePortalSearch();
  const setSearch = useSetPortalSearch();
  const setPageChoice = useSetPageChoice();
  const navigate = useNavigate();
  const { item, person } = useNavLocation();
  const { isFlat } = useVisibilityPolicy();
  const overTime = item === "over-time";
  const { personId } = useViewer();
  const pickTeam = usePickTeam();
  const picked = useMemo(
    () => (metricsParam == null ? null : metricsParam === "none" ? [] : metricsParam.split(",")),
    [metricsParam],
  );
  const setPicked = (next: string[] | null) => {
    setPageChoice({ metrics: next == null ? undefined : next.join(",") || "none" });
  };
  const defaultKeys = useMemo(() => defaultMetricKeys(catalogKeys), [catalogKeys]);
  const offered = useMemo(() => new Set(catalogKeys), [catalogKeys]);
  const catalogSettled =
    definitions.data != null && !personalCatalog.isPending && catalogKeys.length > 0;
  const catalogComplete = catalogSettled && !personalCatalog.isError;
  const pickedKnown = useMemo(() => {
    if (picked == null) return null;
    if (!catalogSettled) return picked;
    return picked.filter((key) => offered.has(key));
  }, [picked, catalogSettled, offered]);
  const selected =
    pickedKnown == null ||
    (picked != null && picked.length > 0 && pickedKnown.length === 0 && catalogSettled)
      ? defaultKeys
      : pickedKnown;
  useEffect(() => {
    if (metricsParam == null || metricsParam === "none" || !catalogComplete) return;
    const keys = metricsParam.split(",");
    const kept = keys.filter((key) => offered.has(key));
    if (kept.length === keys.length) return;
    setSearch({ metrics: kept.length > 0 ? kept.join(",") : undefined }, { replace: true });
  }, [metricsParam, catalogComplete, offered, setSearch]);
  const setSelected = (action: SetStateAction<string[]>) =>
    setPicked(typeof action === "function" ? action(selected) : action);
  const metricKeys = useMemo(() => {
    const chosen = new Set(selected);
    return orderMetricKeys(
      catalogKeys.filter((key) => chosen.has(key)),
      defaultMetricOrder(),
    );
  }, [catalogKeys, selected]);

  const { pivot, roster } = orgScope;
  const people = useMemo(
    () => (pivot ? [pivot, ...flattenSubordinates(pivot)] : (roster ?? [])),
    [pivot, roster],
  );
  const members = useMemo<MembersGridMember[]>(
    () =>
      people.map((person) => ({
        entityId: normalizePersonId(person.person_id),
        displayName: personDisplayName(person),
      })),
    [people],
  );
  const memberIds = useMemo(
    () => members.map((member) => member.entityId),
    [members],
  );
  const compared = compareParam
    ? comparedNames(compareParam, members)
    : [];

  const teams = useMemo(() => compareTeams(pivot), [pivot]);
  const timeTeam = overTime ? (teams.find((team) => team.id === person) ?? null) : null;
  const treeLoaded = !orgScope.isLoading && !orgScope.isError;
  const teamOutOfScope = treeLoaded && overTime && timeTeam == null;
  useEffect(() => {
    if (!teamOutOfScope) return;
    void navigate({
      ...linkTo({
        zone: "people",
        person: isFlat ? undefined : person,
        item: "metrics",
      }),
      search: (prev) => ({ ...prev, ...LEAVE_TEAM_TIME }),
      replace: true,
    });
  }, [teamOutOfScope, navigate, isFlat, person]);

  const weeks = weeksParam ?? DEFAULT_TEAM_TIME_WEEKS;
  const today = localToday();
  const change = resolveChangeDate(changeParam, weeks, today);
  const periods = useMemo(() => teamTimePeriods(change, weeks), [change, weeks]);
  usePageTitle(
    timeTeam
      ? t("people.team_possessive", { name: timeTeam.name })
      : compared.length > 0
        ? compared.join(", ")
        : null,
  );

  const requestKeys = useMemo(() => requestedMetricKeys(metricKeys), [metricKeys]);
  const data = useMetricsViewData(
    requestKeys,
    timeTeam ? timeTeam.memberIds : memberIds,
    timeTeam ? periods.after : dateRange,
    personalDefinitions,
    timeTeam,
  );
  // Known bug: Before uses today's team members, not the team before the change date.
  // https://github.com/hello1101n/insight/issues/193
  const before = useMetricsViewData(
    timeTeam ? requestKeys : NO_KEYS,
    timeTeam ? timeTeam.memberIds : NO_IDS,
    periods.before,
    personalDefinitions,
    timeTeam,
  );
  const byKey = useMemo(() => withCombinedResults(data.byKey), [data.byKey]);
  const beforeByKey = useMemo(() => withCombinedResults(before.byKey), [before.byKey]);
  const compareTeamOverTime = (teamId: string) => {
    const target: NavTarget = {
      zone: "people",
      person: isFlat ? undefined : teamId,
      item: "over-time",
    };
    const stored = validatePortalSearch(storedSearchForPath(filledPath(target), personId));
    const teamWeeks = weeksParam ?? stored.weeks ?? DEFAULT_TEAM_TIME_WEEKS;
    if (!isFlat) pickTeam(teamId);
    void navigate({
      ...linkTo(target),
      search: (prev) => ({
        ...(teamId === person ? { ...prev, compare: undefined } : searchForOtherTeam(prev)),
        change: resolveChangeDate(changeParam ?? stored.change, teamWeeks, today),
        weeks: teamWeeks,
      }),
    });
  };

  const gate = orgScopeGate({
    "data-testid": TEST_ID,
    viewerLoading: orgScope.isLoading,
    viewerError: orgScope.isError,
    membersLoading: false,
    membersError: false,
    memberCount: members.length,
    gridPending: definitions.isPending,
    gridError: definitions.isError || data.isError || before.isError,
    emptyLabel: t("metrics_view.no_people"),
    onRetry: () => {
      orgScope.refetch();
      void definitions.refetch();
      data.refetch();
      before.refetch();
    },
  });

  return (
    <div data-testid={TEST_ID} className="flex flex-col gap-3 p-4 md:p-6">
      <div className="flex flex-wrap items-center gap-2">
        <PaneToggle />
        <h1 className="text-lg font-semibold tracking-tight">{t("metrics_view.title")}</h1>
        <ScopeChip label={orgScope.label} />
        <Popover>
          <PopoverTrigger
            render={
              <Button
                type="button"
                variant="outline"
                size="sm"
                icon={<Columns3 />}
                className="ms-auto"
              >
                {t("metrics_view.count", {
                  picked: metricKeys.length,
                  total: catalogKeys.length,
                })}
              </Button>
            }
          />
          <PopoverContent
            align="end"
            className="max-h-[70svh] w-[min(56rem,90vw)] overflow-y-auto"
          >
            <div className="flex items-center gap-2 border-b px-4 py-2">
              <span className="me-auto text-sm text-muted-foreground tabular-nums">
                {t("metrics_view.selected_count", { count: metricKeys.length })}
              </span>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => setPicked(null)}
              >
                {t("metrics_view.reset_to_defaults")}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                aria-label={t("metrics_view.select_all_metrics")}
                onClick={() => setPicked(catalogKeys)}
              >
                {t("metrics_view.select_all")}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                aria-label={t("metrics_view.clear_all_metrics")}
                onClick={() => setPicked([])}
              >
                {t("metrics_view.clear_all")}
              </Button>
            </div>
            <ReportMetricPicker
              families={families}
              selected={selected}
              setSelected={setSelected}
            />
          </PopoverContent>
        </Popover>
      </div>
      {gate ??
        (timeTeam ? (
          <TeamTimeBody
            team={timeTeam}
            members={members}
            teams={teams}
            metricKeys={metricKeys}
            personal={personalByKey}
            after={{ ...data, byKey }}
            before={{ ...before, byKey: beforeByKey }}
            periods={periods}
            change={change}
            weeks={weeks}
            today={today}
            onCompareTeam={compareTeamOverTime}
          />
        ) : (
          <PeopleBody
            key={orgScope.pivotPersonId}
            pivot={pivot}
            people={people}
            members={members}
            metricKeys={metricKeys}
            byKey={byKey}
            personal={personalByKey}
            personalPending={data.personalPending}
            personalFailed={data.personalFailed}
            loading={data.isPending}
            range={dateRange}
            onCompareTeam={compareTeamOverTime}
          />
        ))}
    </div>
  );
}
