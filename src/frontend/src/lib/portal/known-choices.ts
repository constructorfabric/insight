import type { QueryClient } from "@tanstack/react-query";

import type { MetricDefinitionListResponse } from "@/api/metric-definitions-client";
import type { PersonalMetric } from "@/api/personal-metrics-client";
import type { ScoreList } from "@/api/scoring-client";
import { withCombinedColumns } from "@/lib/portal/metrics-view-combined";

export interface KnownChoices {
  roles?: ReadonlySet<string>;
  metrics?: ReadonlySet<string>;
  people?: ReadonlySet<string>;
}

export function knownChoicesFromCache(client: QueryClient): KnownChoices {
  const known: KnownChoices = {};
  const roles = rolesFromCache(client);
  if (roles) known.roles = roles;
  const metrics = metricsFromCache(client);
  if (metrics) known.metrics = metrics;
  return known;
}

function rolesFromCache(client: QueryClient): ReadonlySet<string> | undefined {
  const roles = new Set<string>();
  let loaded = false;
  for (const query of client.getQueryCache().findAll({ queryKey: ["scoring", "list"] })) {
    const data = query.state.data as ScoreList | undefined;
    if (!data?.roles) continue;
    loaded = true;
    for (const role of data.roles) roles.add(role.id.toLowerCase());
  }
  return loaded ? roles : undefined;
}

function metricsFromCache(client: QueryClient): ReadonlySet<string> | undefined {
  const definitions = client.getQueryData<MetricDefinitionListResponse>(["metric-definitions"]);
  if (!definitions) return undefined;
  const metrics = new Set(
    withCombinedColumns(definitions.metrics).map((metric) => metric.metric_key),
  );
  const personal = client.getQueryData<PersonalMetric[]>(["personal-metrics"]);
  if (!personal) return undefined;
  for (const metric of personal) metrics.add(`personal.${metric.id}`);
  return metrics;
}
