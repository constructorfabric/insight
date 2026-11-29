import { useQueries, useQuery } from "@tanstack/react-query";
import { useMemo } from "react";

import {
  fetchPersonalMetrics,
  fetchPersonalValues,
  type PersonalMetric,
  type PersonalValuesRequest,
} from "@/api/personal-metrics-client";
import type { DateRange } from "@/api/period-to-date-range";
import {
  chunkEntityIds,
  mergeNormalizedResults,
  type NormalizedMetricResult,
} from "@/lib/metrics/collection";
import { normalizePersonId } from "@/lib/metrics/entity";
import { chunkKeys, type CompareTeam } from "@/lib/portal/metrics-view";
import {
  exclusiveEnd,
  failedPersonalKeys,
  isPersonalKey,
  personalDefinition,
  personalResults,
  PERSONAL_PREFIX,
  type PersonalMetricDefinition,
} from "@/lib/portal/personal-metrics";
import {
  useMetricCollectionSet,
  type KeyedCollection,
} from "@/queries/metric-results";

export const MAX_METRICS_PER_REQUEST = 50;
export const MAX_PEOPLE_PER_PERSONAL_REQUEST = 1000;

const NO_PERSONAL: readonly PersonalMetricDefinition[] = [];

export interface MetricsViewData {
  byKey: Map<string, NormalizedMetricResult>;
  isPending: boolean;
  isError: boolean;
  personalPending: ReadonlySet<string>;
  personalFailed: ReadonlySet<string>;
  teamValues: ReadonlyMap<string, number | null>;
  refetch: () => void;
}

function toDefinitions(metrics: PersonalMetric[]): PersonalMetricDefinition[] {
  return metrics.map(personalDefinition);
}

export function usePersonalMetricDefinitions() {
  return useQuery({
    queryKey: ["personal-metrics"],
    queryFn: fetchPersonalMetrics,
    staleTime: 5 * 60 * 1000,
    select: toDefinitions,
  });
}

export function useMetricsViewData(
  metricKeys: readonly string[],
  personIds: string[],
  range: DateRange,
  personal: readonly PersonalMetricDefinition[] = NO_PERSONAL,
  team: CompareTeam | null = null,
): MetricsViewData {
  const analyticsKeys = useMemo(
    () => metricKeys.filter((key) => !isPersonalKey(key)),
    [metricKeys],
  );
  const personalKeys = useMemo(() => metricKeys.filter(isPersonalKey), [metricKeys]);
  const collections = useMemo<readonly KeyedCollection[]>(
    () =>
      chunkKeys(analyticsKeys, MAX_METRICS_PER_REQUEST).map((chunk, index) => ({
        key: `metrics-view-${index}`,
        collection: {
          metrics: chunk.map((key) => ({ key, views: [{ view: "period" }] })),
        },
      })),
    [analyticsKeys],
  );
  const entity = useMemo(
    () => ({ type: "person" as const, ids: personIds }),
    [personIds],
  );

  const set = useMetricCollectionSet(collections, entity, range);
  const own = usePersonalValues(personalKeys, personIds, range, personal, team);

  const results = [...set.values()];

  return {
    byKey: new Map([...results.flatMap((result) => [...result.byKey]), ...own.byKey]),
    isPending: results.some((result) => result.isPending),
    isError: results.some((result) => result.isError),
    personalPending: own.pending,
    personalFailed: own.failed,
    teamValues: own.teamValues,
    refetch: () => {
      for (const result of results) result.refetch();
      own.refetch();
    },
  };
}

function usePersonalValues(
  keys: readonly string[],
  personIds: readonly string[],
  range: DateRange,
  definitions: readonly PersonalMetricDefinition[],
  team: CompareTeam | null,
) {
  const teamId = team?.id;
  const teamMembers = team?.memberIds;
  const requests = useMemo(() => {
    if (!range.from || !range.to) return [];

    const ids = uniqueIds(personIds);
    if (ids.length === 0) return [];

    const { from, to } = exclusiveEnd(range);
    const members = teamMembers ? uniqueIds(teamMembers) : [];
    return chunkKeys(keys, MAX_METRICS_PER_REQUEST).flatMap((chunk) => {
      const metrics = chunk.map((key) => key.slice(PERSONAL_PREFIX.length));
      const forPersons = chunkEntityIds(ids, MAX_PEOPLE_PER_PERSONAL_REQUEST).map((chunkIds) => ({
        keys: chunk,
        team: false,
        request: { metrics, person_ids: chunkIds, from, to } satisfies PersonalValuesRequest,
      }));
      if (teamId == null || members.length === 0) return forPersons;

      return [
        ...forPersons,
        {
          keys: chunk,
          team: true,
          request: {
            metrics,
            person_ids: [],
            teams: [{ id: teamId, person_ids: members }],
            from,
            to,
          } satisfies PersonalValuesRequest,
        },
      ];
    });
  }, [keys, personIds, range, teamId, teamMembers]);

  const queries = useQueries({
    queries: requests.map(({ request }) => ({
      queryKey: ["personal-metrics", "values", request],
      queryFn: () => fetchPersonalValues(request),
    })),
  });

  const merged = mergeNormalizedResults(
    requests.map(({ keys: chunk, team: forTeam }, index) => {
      const data = forTeam ? undefined : queries[index]?.data;
      return data ? personalResults(data, chunk) : new Map<string, NormalizedMetricResult>();
    }),
  );
  const teamValues = new Map<string, number | null>();
  requests.forEach(({ keys: chunk, team: forTeam }, index) => {
    if (!forTeam) return;

    const rows = queries[index]?.data?.teams ?? [];
    for (const key of chunk) {
      const id = key.slice(PERSONAL_PREFIX.length);
      const row = rows.find((one) => one.metric === id && one.team === teamId);
      teamValues.set(key, row?.value ?? null);
    }
  });
  const byKey = new Map<string, NormalizedMetricResult>();
  for (const definition of definitions) {
    if (!keys.includes(definition.metric_key)) continue;

    byKey.set(definition.metric_key, {
      metric_key: definition.metric_key,
      label: definition.label,
      ...(definition.description ? { description: definition.description } : {}),
      unit: definition.unit,
      computation: "sum",
      format: definition.format,
      direction: definition.direction,
      period: merged.get(definition.metric_key)?.period,
    });
  }

  const pending = new Set<string>();
  const failed = new Set<string>();
  requests.forEach(({ keys: chunk }, index) => {
    const query = queries[index];
    if (query?.isPending) for (const key of chunk) pending.add(key);
    else if (query?.isError) for (const key of chunk) failed.add(key);
    else if (query?.data) for (const key of failedPersonalKeys(query.data, chunk)) failed.add(key);
  });

  return {
    byKey,
    pending,
    failed,
    teamValues,
    refetch: () => {
      for (const query of queries) void query.refetch();
    },
  };
}

function uniqueIds(ids: readonly string[]): string[] {
  return [...new Set(ids.map(normalizePersonId).filter(Boolean))].sort();
}
