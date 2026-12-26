import { useMemo } from "react";
import { useTranslation } from "react-i18next";

import { AttentionList } from "@/components/portal/attention-list";
import { MemberFilter } from "@/components/portal/member-filter";
import {
  selectedMembers,
  type MemberSelection,
} from "@/components/portal/member-selection";
import { ScopeChip } from "@/components/portal/metrics-view/scope-chip";
import { orgScopeGate } from "@/components/portal/org-scope-gate";
import {
  MembersGrid,
  type MembersGridProps,
} from "@/components/widgets/dashboard/members-grid";
import { Button, Switch, Card, CardContent } from "@gears-frontx/ui-kit";
import { useViewer } from "@/auth";
import { usePortalPeriod } from "@/hooks/use-portal-period";
import { pageKey, rememberChoice, usePagePath } from "@/lib/portal/portal-choices";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { formatMetricValue } from "@/lib/format";
import {
  attentionSummary,
  computeAttentionFlags,
} from "@/lib/insight/attention-flags";
import { headlineMetricKeys, GROUPS } from "@/lib/insight/groups";
import {
  cohortKey,
  collectRosterAttrs,
} from "@/lib/insight/slices";
import { quantile, withinCohortPeer } from "@/lib/insight/within-team-peer";
import {
  forEntity,
  type MetricCollectionConfig,
  type NormalizedMetricResult,
} from "@/lib/metrics/collection";
import { normalizePersonId } from "@/lib/metrics/entity";
import {
  usePortalNavActions,
  usePortalScope,
  usePortalSlice,
} from "@/lib/portal/portal-nav";
import { isAdditive } from "@/lib/portal/metric-stats";
import { useCohortLabel } from "@/lib/portal/use-cohort-label";
import { useOrgScope } from "@/lib/portal/use-org-scope";
import { useMemberGridData } from "@/queries/member-grid";
import { TEXT_FIGURE } from "@/lib/type-scale";
import { cn } from "@/lib/utils";

const EMPTY_COLLECTION: MetricCollectionConfig = { metrics: [] };

function selectionFromMembers(
  membersParam: string | undefined,
  members: readonly { entityId: string }[],
): MemberSelection {
  if (membersParam == null) return { kind: "all" };
  if (membersParam === "none") return { kind: "selected", ids: new Set() };
  const known = new Set(members.map((member) => member.entityId));
  const ids = membersParam.split(",").filter((id) => known.has(id));
  if (ids.length === 0) return { kind: "all" };
  return { kind: "selected", ids: new Set(ids) };
}

function TeamMembersSection({ members, ...gridProps }: MembersGridProps) {
  const { t } = useTranslation();
  const { personId } = useViewer();
  const path = usePagePath();
  const membersParam = usePortalSearch().members;
  const setSearch = useSetPortalSearch();
  const selection = selectionFromMembers(membersParam, members);
  const setSelection = (next: MemberSelection) => {
    const value =
      next.kind === "all" ? undefined : next.ids.size === 0 ? "none" : [...next.ids].join(",");
    setSearch({ members: value }, { replace: true });
    rememberChoice(personId, "members", value, pageKey(path));
  };
  const visibleMembers = useMemo(
    () => selectedMembers(members, selection),
    [members, selection],
  );

  return (
    <section className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-3">
        <p className="text-xs font-medium tracking-wider text-muted-foreground uppercase">
          {t("common.team_sections_meta.members")}
        </p>
        <MemberFilter
          members={members}
          selection={selection}
          onChange={setSelection}
        />
      </div>
      {visibleMembers.length > 0 ? (
        <Card>
          <CardContent>
            <MembersGrid {...gridProps} members={visibleMembers} persistSort />
          </CardContent>
        </Card>
      ) : (
        <Card>
          <CardContent className="flex min-h-40 flex-col items-center justify-center gap-3 text-center">
            <p className="text-sm text-muted-foreground">{t("people.no_people_selected")}</p>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => setSelection({ kind: "all" })}
            >
              {t("people.show_all")}
            </Button>
          </CardContent>
        </Card>
      )}
    </section>
  );
}

export function TeamStateView() {
  const { t } = useTranslation();
  const { dateRange, compareTo } = usePortalPeriod();

  const orgScope = useOrgScope();
  const portalScope = usePortalScope();
  const { setScope } = usePortalNavActions();
  const { pivot, members } = orgScope;

  const memberIds = useMemo(
    () => members.map((m) => normalizePersonId(m.person_id)),
    [members],
  );
  const nameByEntity = useMemo(
    () => new Map(members.map((m) => [normalizePersonId(m.person_id), m.name])),
    [members],
  );
  const personIdByEntity = useMemo(
    () => new Map(members.map((m) => [normalizePersonId(m.person_id), m.person_id])),
    [members],
  );
  const gridMembers = useMemo(
    () =>
      members.map((member) => ({
        entityId: normalizePersonId(member.person_id),
        displayName: member.name,
      })),
    [members],
  );

  const attrByEntity = useMemo(
    () => collectRosterAttrs(pivot, normalizePersonId),
    [pivot],
  );
  const slice = usePortalSlice();
  const cohortOf = useMemo(
    () => (id: string) => cohortKey(attrByEntity.get(id), slice),
    [attrByEntity, slice],
  );
  const cohortLabel = useCohortLabel();

  const headlineKeys = useMemo(() => headlineMetricKeys(), []);
  const gridCollection = useMemo<MetricCollectionConfig>(() => {
    const want = new Set(headlineKeys);
    const byKey = new Map<string, MetricCollectionConfig["metrics"][number]>();
    for (const g of GROUPS) {
      for (const m of g.collection.metrics) {
        if (want.has(m.key) && !byKey.has(m.key)) byKey.set(m.key, m);
      }
    }
    return { metrics: [...byKey.values()] };
  }, [headlineKeys]);

  const grid = useMemberGridData(
    gridCollection.metrics.length ? gridCollection : EMPTY_COLLECTION,
    { type: "person", ids: memberIds },
    dateRange,
    compareTo,
  );

  const teamName = orgScope.label;

  const summary = useMemo(() => {
    return headlineKeys
      .map((key) => grid.byKey.get(key))
      .filter((r): r is NormalizedMetricResult => Boolean(r))
      .map((r) => {
        const vals = memberIds
          .map((id) => forEntity(r, id).value)
          .filter((v): v is number => v != null && Number.isFinite(v));
        if (vals.length === 0) return null;
        const isSum = isAdditive(r);
        const value = isSum
          ? vals.reduce((a, b) => a + b, 0)
          : quantile([...vals].sort((a, b) => a - b), 0.5);
        return {
          key: r.metric_key,
          label: r.short_label ?? r.label,
          text: formatMetricValue(value, r.format, r.unit),
          kind: isSum ? "team total" : "team median",
        };
      })
      .filter((x): x is NonNullable<typeof x> => x != null)
      .slice(0, 6);
  }, [headlineKeys, grid.byKey, memberIds]);

  const flags = useMemo(
    () =>
      computeAttentionFlags({
        headlineKeys,
        byKey: grid.byKey,
        previousByKey: grid.previousByKey,
        memberIds,
        cohortOf,
        nameOf: (id) => nameByEntity.get(id) ?? id,
        personIdOf: (id) => personIdByEntity.get(id) ?? id,
        cohortLabel,
      }),
    [
      headlineKeys,
      grid.byKey,
      grid.previousByKey,
      memberIds,
      nameByEntity,
      personIdByEntity,
      cohortOf,
      cohortLabel,
    ],
  );

  const shownKeys = useMemo(
    () =>
      headlineKeys.filter((k) => {
        const r = grid.byKey.get(k);
        return (
          !!r &&
          memberIds.some((id) => {
            const v = forEntity(r, id).value;
            return v != null && Number.isFinite(v);
          })
        );
      }),
    [headlineKeys, grid.byKey, memberIds],
  );
  const heatByKey = useMemo(() => {
    const m = new Map<string, NormalizedMetricResult>();
    for (const k of shownKeys) {
      const r = grid.byKey.get(k);
      if (r) m.set(k, withinCohortPeer(r, memberIds, cohortOf));
    }
    return m;
  }, [shownKeys, grid.byKey, memberIds, cohortOf]);

  const gate = orgScopeGate({
    "data-testid": "page-people-roster",
    viewerLoading: orgScope.isLoading,
    viewerError: orgScope.isError,
    membersLoading: false,
    membersError: false,
    memberCount: members.length,
    gridPending: grid.isPending,
    gridError: grid.isError,
    emptyLabel: t("people.empty_scope"),
    onRetry: () => {
      orgScope.refetch();
      grid.refetch();
    },
  });
  if (gate) return gate;

  const flaggedPeople = new Set(flags.map((f) => f.personId)).size;

  return (
    <div data-testid="page-people-roster" className="flex flex-col gap-6 p-4 md:p-6">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h1 className="text-lg font-semibold tracking-tight">
            {teamName ? t("people.team_possessive", { name: teamName }) : t("common.table.team")}
          </h1>
          <ScopeChip label={orgScope.label} />
          <p className="text-sm text-muted-foreground">
            {t("people.people_state", { count: members.length })}
          </p>
        </div>
        {orgScope.canDirectOnly ? (
          <label className="flex cursor-pointer items-center gap-2 text-sm select-none">
            <span>{t("people.direct_reports_only")}</span>
            <Switch
              checked={portalScope.directOnly}
              onCheckedChange={(directOnly) => setScope({ directOnly })}
            />
          </label>
        ) : null}
      </div>

      {summary.length > 0 ? (
        <div className="grid grid-cols-[repeat(auto-fit,minmax(10rem,1fr))] gap-3">
          {summary.map((s) => (
            <Card key={s.key}>
              <CardContent>
                <div className="text-xs font-medium text-muted-foreground">{s.label}</div>
                <div className={cn("mt-1", TEXT_FIGURE)}>{s.text}</div>
                <div className="text-xs text-muted-foreground">
                  {s.kind === "team total"
                    ? t("people.team_total")
                    : t("people.team_median")}
                </div>
              </CardContent>
            </Card>
          ))}
        </div>
      ) : null}

      <AttentionList
        flags={flags}
        summary={attentionSummary(flags, flaggedPeople, members.length)}
      />

      <TeamMembersSection
        key={`${orgScope.pivotPersonId}:${portalScope.directOnly}`}
        members={gridMembers}
        defaultSort="input"
        metricKeys={shownKeys}
        byKey={heatByKey}
        previousByKey={grid.previousByKey}
        caption={t("people.caption", {
          team: teamName || t("common.table.team"),
        })}
        cohortLabel={cohortLabel}
      />
    </div>
  );
}
