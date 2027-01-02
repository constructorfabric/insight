import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { useMemo } from "react";

import {
  listMetricDefinitions,
  type MetricDefinition,
  type MetricDefinitionListResponse,
} from "@/api/metric-definitions-client";
import type { MetricEvidenceSelection } from "@/api/metric-drilldown-client";
import type { CatalogRead } from "@/lib/metrics/collection";
import { withTypeDimension } from "@/lib/metrics/provider-links";

export interface MetricDefinitionGroup {
  prefix: string;
  metrics: MetricDefinition[];
}

export function groupByKeyPrefix(
  metrics: MetricDefinition[]
): MetricDefinitionGroup[] {
  const groups = new Map<string, MetricDefinition[]>();
  for (const metric of metrics) {
    const dot = metric.metric_key.indexOf(".");
    const prefix =
      dot > 0 ? metric.metric_key.slice(0, dot) : metric.metric_key;
    const bucket = groups.get(prefix);
    if (bucket) {
      bucket.push(metric);
    } else {
      groups.set(prefix, [metric]);
    }
  }
  return [...groups.entries()].map(([prefix, grouped]) => ({
    prefix,
    metrics: grouped,
  }));
}

export function useMetricDefinitions(): UseQueryResult<
  MetricDefinitionGroup[]
> {
  return useQuery({
    queryKey: ["metric-definitions"],
    queryFn: listMetricDefinitions,
    staleTime: 5 * 60 * 1000,
    select: (data) => groupByKeyPrefix(data.metrics),
  });
}

export function useMetricDefinitionsResponse(): UseQueryResult<MetricDefinitionListResponse> {
  return useQuery({
    queryKey: ["metric-definitions"],
    queryFn: listMetricDefinitions,
    staleTime: 5 * 60 * 1000,
  });
}

export function useCollectionBoundary(metricKey: string): CollectionBoundary {
  const definition = useMetricDefinition(metricKey);
  return {
    collectedFrom: definition?.first_observed_date ?? null,
    collectedThrough: definition?.last_observed_date ?? null,
    settledThrough: definition?.settled_through ?? null,
  };
}

export function useMetricDefinition(
  metricKey: string | null
): MetricDefinition | null {
  const { data } = useMetricDefinitionsResponse();
  return (
    data?.metrics.find((metric) => metric.metric_key === metricKey) ?? null
  );
}

export interface CollectionBoundary {
  collectedFrom: string | null;
  collectedThrough: string | null;
  settledThrough: string | null;
}

export type DeclaredMetricDimensions = CatalogRead<
  ReadonlyMap<string, ReadonlySet<string>>
>;

function catalogRead<T>(
  data: MetricDefinitionListResponse | undefined,
  isPending: boolean,
  read: (catalog: MetricDefinitionListResponse) => T
): CatalogRead<T> {
  if (data) return { status: "ready", value: read(data) };
  return isPending ? { status: "pending" } : { status: "unreadable" };
}

export function useDeclaredMetricDimensions(): DeclaredMetricDimensions {
  const { data, isPending } = useQuery({
    queryKey: ["metric-definitions"],
    queryFn: listMetricDefinitions,
    staleTime: 5 * 60 * 1000,
  });
  return useMemo(
    () =>
      catalogRead(
        data,
        isPending,
        (catalog) =>
          new Map(
            catalog.metrics.map((m) => [
              m.metric_key,
              new Set(m.dimensions) as ReadonlySet<string>,
            ])
          )
      ),
    [data, isPending]
  );
}

export function useTypedEvidenceSelection<S extends MetricEvidenceSelection>(
  base: S | null
): S | null {
  const declared = useDeclaredMetricDimensions();
  if (!base || declared.status === "pending") return null;
  return withTypeDimension(
    base,
    declared.status === "ready"
      ? declared.value.get(base.metric_key)
      : undefined
  );
}

export type AvailableMetricKeys = CatalogRead<ReadonlySet<string>>;

export function useAvailableMetricKeys(): AvailableMetricKeys {
  const { data, isPending } = useQuery({
    queryKey: ["metric-definitions"],
    queryFn: listMetricDefinitions,
    staleTime: 5 * 60 * 1000,
  });
  return useMemo(
    () =>
      catalogRead(
        data,
        isPending,
        (catalog) =>
          new Set(
            catalog.metrics
              .filter((m) => m.is_enabled && m.schema_status !== "error")
              .map((m) => m.metric_key)
          )
      ),
    [data, isPending]
  );
}
