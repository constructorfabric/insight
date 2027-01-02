import { useTranslation } from "react-i18next";

import { resolveText } from "@/i18n/localized-text";
import { visibleGroups, type GroupId } from "@/lib/insight/groups";
import {
  partState,
  everObservedMetricKeys,
  type PartState,
} from "@/lib/insight/coverage";
import { injectCohortPeer } from "@/lib/insight/within-team-peer";
import { countableSignals } from "@/lib/insight/metric-containment";
import {
  gradeSectionStanding,
  rankCounts,
  sectionStandingPhrase,
} from "@/lib/scoring";
import { forEntity, projectViews } from "@/lib/metrics/collection";
import { normalizePersonId } from "@/lib/metrics/entity";
import { derivePeerStanding } from "@/lib/metrics/peer-standing";
import { usePersonCohort } from "@/lib/portal/use-person-cohort";
import type { Status } from "@/lib/status";
import { usePortalPeriod } from "@/hooks/use-portal-period";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { usePersonAccess } from "@/lib/portal/use-person-access";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { useMetricDefinitionsResponse } from "@/queries/metric-definitions";
import {
  useMetricCollectionSet,
  type MetricCollectionResult,
} from "@/queries/metric-results";

export type SectionStanding = { id: GroupId; title: string } & (
  | { state: "pending" }
  | { state: "reads"; status: Status; phrase: string }
  | { state: Exclude<PartState, "reads"> }
);

const CLOSED_ENTITY = { type: "person" as const, ids: [] as string[] };

export function useSelectedPersonSection(): GroupId | null {
  const { zone, item } = useNavLocation();
  const showPlanned = usePortalShowPlanned();

  return zone === "person" && visibleGroups(showPlanned).some((def) => def.id === item)
    ? (item as GroupId)
    : null;
}

export function usePersonSectionCollection(
  personId: string
): Map<string, MetricCollectionResult> {
  const { dateRange, compareTo } = usePortalPeriod();
  const access = usePersonAccess(personId);
  const entityId = access === "allow" ? normalizePersonId(personId) : "";
  const showPlanned = usePortalShowPlanned();
  const selectedSection = useSelectedPersonSection();

  return useMetricCollectionSet(
    visibleGroups(showPlanned).map((def) => ({
      key: def.id,
      collection: projectViews(def.collection, ["period", "peer"]),
    })),
    { type: "person" as const, ids: entityId ? [entityId] : [] },
    dateRange,
    selectedSection == null ? compareTo : undefined
  );
}

export function usePersonSectionCohort(
  personId: string
): Map<string, MetricCollectionResult> {
  const { dateRange } = usePortalPeriod();
  const cohortIds = usePersonCohort(normalizePersonId(personId));
  const showPlanned = usePortalShowPlanned();

  return useMetricCollectionSet(
    cohortIds.length
      ? visibleGroups(showPlanned).map((def) => ({
          key: def.id,
          collection: projectViews(def.collection, ["period"]),
        }))
      : [],
    cohortIds.length
      ? { type: "person" as const, ids: cohortIds }
      : CLOSED_ENTITY,
    dateRange
  );
}

export function usePersonSectionStandings(personId: string): SectionStanding[] {
  const { t } = useTranslation();
  const entityId = normalizePersonId(personId);
  const showPlanned = usePortalShowPlanned();
  const groups = visibleGroups(showPlanned);

  const groupData = usePersonSectionCollection(personId);

  const definitions = useMetricDefinitionsResponse();

  const cohortIds = usePersonCohort(entityId);
  const cohortGroup = usePersonSectionCohort(personId);

  const reachable = everObservedMetricKeys(definitions.data?.metrics ?? []);

  return groups.map((def): SectionStanding => {
    const section = { id: def.id, title: resolveText(t, def.title) };
    const result = groupData.get(def.id);
    if (definitions.isPending || !result || result.isPending) {
      return { ...section, state: "pending" };
    }

    const cohort = cohortGroup.get(def.id);
    const byKey =
      cohortIds.length && cohort
        ? injectCohortPeer(result.byKey, cohort.byKey, cohortIds)
        : result.byKey;
    const part = partState(def, byKey, entityId, reachable);
    if (part !== "reads") return { ...section, state: part };

    const ranks = def.collection.metrics.flatMap((m) => {
      const metric = byKey.get(m.key);
      if (!metric) return [];
      const data = forEntity(metric, entityId);
      const standing = derivePeerStanding(metric.direction, {
        value: data.value,
        absence: data.absence,
        peer:
          metric.peer?.values.find(
            (v: { entity_id: string }) => v.entity_id === entityId,
          ) ?? null,
      });
      return [{ row: m.key, rank: standing.rank }];
    });
    const counts = rankCounts(
      countableSignals(
        ranks,
        (entry) => entry.row,
        (entry) => entry.rank,
      ),
    );

    return {
      ...section,
      state: "reads",
      status: gradeSectionStanding(counts),
      phrase: sectionStandingPhrase(counts),
    };
  });
}
