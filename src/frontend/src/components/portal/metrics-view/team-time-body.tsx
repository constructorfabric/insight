import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";

import { MetricsChangeDatePanel } from "@/components/portal/metrics-change-date-panel";
import { MetricsComparePicker } from "@/components/portal/metrics-compare-picker";
import { MetricsDownloadMenu } from "@/components/portal/metrics-download-menu";
import { MetricsTeamTimeTable } from "@/components/portal/metrics-team-time-table";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import type { MembersGridMember } from "@/components/widgets/dashboard/members-grid";
import { Button } from "@gears-frontx/ui-kit";
import { useViewer } from "@/auth";
import {
  latestChangeDate,
  resolveChangeDate,
  type TeamTimePeriods,
  type TeamTimeWeeks,
} from "@/lib/portal/metrics-team-time";
import { keysWithData, type CompareTeam } from "@/lib/portal/metrics-view";
import { teamTimeFilename, teamTimeMatrix } from "@/lib/portal/metrics-view-export";
import { pageKey, rememberChoice, usePagePath } from "@/lib/portal/portal-choices";
import { linkTo } from "@/lib/portal/portal-routes";
import { useSetPortalSearch } from "@/lib/portal/portal-search";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useVisibilityPolicy } from "@/queries/identity-me";
import type { PersonalMetricDefinition } from "@/lib/portal/personal-metrics";
import type { MetricsViewData } from "@/queries/metrics-view";

import { EmptyNote } from "./empty-note";
import { LEAVE_TEAM_TIME } from "./leave-team-time";

export function TeamTimeBody({
  team,
  members,
  teams,
  metricKeys,
  personal,
  after,
  before,
  periods,
  change,
  weeks,
  today,
  onCompareTeam,
}: {
  team: CompareTeam;
  members: readonly MembersGridMember[];
  teams: readonly CompareTeam[];
  metricKeys: readonly string[];
  personal: ReadonlyMap<string, PersonalMetricDefinition>;
  after: MetricsViewData;
  before: MetricsViewData;
  periods: TeamTimePeriods;
  change: string;
  weeks: TeamTimeWeeks;
  today: Date;
  onCompareTeam: (teamId: string) => void;
}) {
  const { t } = useTranslation();
  const setSearch = useSetPortalSearch();
  const navigate = useNavigate();
  const { person } = useNavLocation();
  const { isFlat } = useVisibilityPolicy();
  const { personId } = useViewer();
  const path = usePagePath();
  const loading =
    after.isPending ||
    before.isPending ||
    after.personalPending.size > 0 ||
    before.personalPending.size > 0;
  const withData = new Set([
    ...keysWithData(metricKeys, after.byKey, team.memberIds),
    ...keysWithData(metricKeys, before.byKey, team.memberIds),
  ]);
  const keys = metricKeys.filter((key) => withData.has(key));
  const view = {
    keys,
    after: after.byKey,
    before: before.byKey,
    afterTeam: after.teamValues,
    beforeTeam: before.teamValues,
    memberIds: team.memberIds,
    periods,
  };

  return (
    <section className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-3">
        <MetricsComparePicker
          people={members}
          teams={teams}
          picked={[]}
          onCompare={(ids) => {
            void navigate({
              ...linkTo({
                zone: "people",
                person: isFlat ? undefined : person,
                item: "metrics",
              }),
              search: (prev) => ({
                ...prev,
                ...LEAVE_TEAM_TIME,
                compare: ids.join(","),
              }),
            });
          }}
          team={team.id}
          onCompareTeam={onCompareTeam}
          align="start"
        />
        <p className="text-sm">
          {t("metrics_view.team_roster", {
            team: t("people.team_possessive", { name: team.name }),
            count: team.memberIds.length,
          })}
        </p>
        <div className="ms-auto flex items-center gap-2">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            icon={<X />}
            onClick={() => {
              void navigate({
                ...linkTo({
                  zone: "people",
                  person: isFlat ? undefined : person,
                  item: "metrics",
                }),
                search: (prev) => ({ ...prev, ...LEAVE_TEAM_TIME }),
              });
            }}
          >
            {t("metrics_view.exit_compare")}
          </Button>
          <MetricsDownloadMenu
            matrix={() => teamTimeMatrix(view)}
            filename={(extension) => teamTimeFilename(periods, extension)}
            disabled={metricKeys.length === 0 || loading}
          />
        </div>
      </div>
      <div className="flex flex-col items-start gap-3 lg:flex-row">
        <div className="w-full min-w-0 flex-1">
          {metricKeys.length === 0 ? (
            <EmptyNote text={t("metrics_view.no_metrics")} />
          ) : loading ? (
            <CenteredSpinner className="min-h-[40vh]" />
          ) : (
            <MetricsTeamTimeTable {...view} personal={personal} />
          )}
        </div>
        <div className="w-full shrink-0 lg:w-80">
          <MetricsChangeDatePanel
            change={change}
            weeks={weeks}
            latest={latestChangeDate(weeks, today)}
            onChange={(next) => {
              setSearch({ change: next }, { replace: true });
              rememberChoice(personId, "change", next, pageKey(path));
            }}
            onWeeks={(next) => {
              const nextChange = resolveChangeDate(change, next, today);
              setSearch({ weeks: next, change: nextChange }, { replace: true });
              rememberChoice(personId, "weeks", String(next), pageKey(path));
              rememberChoice(personId, "change", nextChange, pageKey(path));
            }}
          />
        </div>
      </div>
    </section>
  );
}
