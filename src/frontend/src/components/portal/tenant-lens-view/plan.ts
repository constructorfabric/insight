import type { MetricBucket, MetricGroupLimit } from "@/api/metric-results-client";
import type {
  MetricCollectionConfig,
  NormalizedMetricResult,
} from "@/lib/metrics/collection";
import type { TenantLensConfig, TenantSectionSpec } from "@/lib/portal/lens-configs";

export type ResolveView = (
  need: TenantViewNeed
) => NormalizedMetricResult | undefined;

export type HalfWindow = "first-half" | "second-half";

export type TenantViewNeed =
  | { view: "period"; metric: string }
  | { view: "histogram"; metric: string }
  | {
      view: "timeseries";
      metric: string;
      bucket: MetricBucket;
      dimensions?: readonly string[];
      groupLimit?: MetricGroupLimit;
    }
  | {
      view: "breakdown";
      metric: string;
      dimensions: readonly string[];
      window?: HalfWindow;
    }
  | {
      view: "mergeable-breakdown";
      metric: string;
      dimensions: readonly string[];
    };

const MAX_GROUPS = 40;
const SMALL_MULTIPLES_DEFAULT = 12;

export function sectionNeeds(
  section: TenantSectionSpec,
  bucket: MetricBucket
): TenantViewNeed[] {
  switch (section.kind) {
    case "headline":
    case "stat-tiles":
      return section.metrics.map((metric) => ({ view: "period", metric }));
    case "trend":
      return section.metrics.map((metric) => ({
        view: "timeseries",
        metric,
        bucket,
      }));
    case "composition":
      return [
        {
          view: "mergeable-breakdown",
          metric: section.metric,
          dimensions: [section.dimension, ...(section.splitBy ? [section.splitBy] : [])],
        },
      ];
    case "histogram":
      return [{ view: "histogram", metric: section.metric }];
    case "stacked-trend":
      return [
        {
          view: "timeseries",
          metric: section.metric,
          bucket,
          dimensions: [section.splitBy],
        },
      ];
    case "small-multiples":
      return [
        {
          view: "timeseries",
          metric: section.metric,
          bucket,
          dimensions: [section.dimension],
          groupLimit: {
            count: Math.min(section.top ?? SMALL_MULTIPLES_DEFAULT, MAX_GROUPS),
            include_remainder: false,
          },
        },
      ];
    case "scatter":
      return [
        { view: "breakdown", metric: section.x, dimensions: [section.dimension] },
        { view: "breakdown", metric: section.y, dimensions: [section.dimension] },
        ...(section.size
          ? [
              {
                view: "breakdown",
                metric: section.size,
                dimensions: [section.dimension],
              } as const,
            ]
          : []),
      ];
    case "heatmap-hours":
      return [
        {
          view: "timeseries",
          metric: section.metric,
          bucket: "day",
          dimensions: ["hour_block"],
        },
      ];
    case "hour-columns":
      return [
        { view: "breakdown", metric: section.metric, dimensions: ["hour_block"] },
      ];
    case "slope":
    case "momentum":
      return [
        {
          view: "breakdown",
          metric: section.metric,
          dimensions: [section.dimension],
          window: "first-half",
        },
        {
          view: "breakdown",
          metric: section.metric,
          dimensions: [section.dimension],
          window: "second-half",
        },
      ];
    case "marginal-impact":
      return [
        {
          view: "mergeable-breakdown",
          metric: "ci.runs",
          dimensions: ["pipeline", "trigger", "outcome"],
        },
      ];
    case "callout-pair":
      return [
        { view: "period", metric: section.metric },
        { view: "breakdown", metric: section.metric, dimensions: [section.dimension] },
      ];
    case "dumbbell":
      return [
        {
          view: "breakdown",
          metric: section.metric,
          dimensions: [section.dimension, section.splitBy],
        },
      ];
    case "cumulative":
      return [
        {
          view: "mergeable-breakdown",
          metric: section.metric,
          dimensions: [section.dimension],
        },
      ];
    case "decomposition":
      return [
        {
          view: "mergeable-breakdown",
          metric: section.metric,
          dimensions: [section.splitBy],
        },
      ];
    case "verdict-table":
      return [
        {
          view: "timeseries",
          metric: section.metric,
          bucket: "week",
          dimensions: [section.dimension],
          groupLimit: { count: MAX_GROUPS, include_remainder: false },
        },
      ];
    default: {
      const _exhaustive: never = section;
      throw new Error(`Unhandled tenant section: ${JSON.stringify(_exhaustive)}`);
    }
  }
}

export type NeedLocation =
  | { at: "collection"; index: number }
  | { at: "first-half" }
  | { at: "second-half" };

export interface TenantRequestPlan {
  collections: MetricCollectionConfig[];
  halves: MetricCollectionConfig;
  locate(need: TenantViewNeed): NeedLocation | undefined;
}

interface Slot {
  view: "period" | "histogram" | "timeseries" | "breakdown";
  metric: string;
  bucket?: MetricBucket;
  dimensions?: string[];
  groupLimit?: MetricGroupLimit;
  halves?: boolean;
}

interface MergedBreakdown {
  metric: string;
  dimensions: string[];
}

function needSignature(need: TenantViewNeed): string {
  switch (need.view) {
    case "period":
    case "histogram":
      return `${need.view}|${need.metric}`;
    case "timeseries":
      return [
        "timeseries",
        need.metric,
        need.bucket,
        [...(need.dimensions ?? [])].sort().join(","),
        need.groupLimit?.count ?? "",
        need.groupLimit?.include_remainder ?? "",
      ].join("|");
    case "breakdown":
      return [
        "breakdown",
        need.metric,
        [...need.dimensions].sort().join(","),
        need.window ?? "",
      ].join("|");
    case "mergeable-breakdown":
      return [
        "mergeable-breakdown",
        need.metric,
        [...need.dimensions].sort().join(","),
      ].join("|");
  }
}

function slotSignature(slot: Slot): string {
  return [
    slot.view,
    slot.metric,
    slot.bucket ?? "",
    [...(slot.dimensions ?? [])].sort().join(","),
    slot.groupLimit?.count ?? "",
    slot.groupLimit?.include_remainder ?? "",
    slot.halves ? "halves" : "",
  ].join("|");
}

function covers(outer: readonly string[], inner: readonly string[]): boolean {
  return inner.every((dimension) => outer.includes(dimension));
}

function mergeBreakdowns(
  needs: readonly TenantViewNeed[]
): Map<string, MergedBreakdown> {
  const merged: MergedBreakdown[] = [];
  const mergedFor = new Map<string, MergedBreakdown>();
  for (const need of needs) {
    if (need.view !== "mergeable-breakdown") continue;
    const sig = needSignature(need);
    if (mergedFor.has(sig)) continue;

    const sameMetric = merged.filter((m) => m.metric === need.metric);
    let target = sameMetric.find((m) => covers(m.dimensions, need.dimensions));
    if (!target) {
      target = sameMetric.find((m) => covers(need.dimensions, m.dimensions));
      if (target) {
        target.dimensions = [
          ...new Set([...target.dimensions, ...need.dimensions]),
        ];
      }
    }
    if (!target) {
      target = { metric: need.metric, dimensions: [...need.dimensions] };
      merged.push(target);
    }
    mergedFor.set(sig, target);
  }
  return mergedFor;
}

function slotFor(
  need: TenantViewNeed,
  mergedFor: ReadonlyMap<string, MergedBreakdown>
): Slot {
  switch (need.view) {
    case "period":
    case "histogram":
      return { view: need.view, metric: need.metric };
    case "timeseries":
      return {
        view: "timeseries",
        metric: need.metric,
        bucket: need.bucket,
        dimensions: need.dimensions ? [...need.dimensions] : undefined,
        groupLimit: need.groupLimit,
      };
    case "breakdown":
      return {
        view: "breakdown",
        metric: need.metric,
        dimensions: [...need.dimensions],
        halves: Boolean(need.window),
      };
    case "mergeable-breakdown":
      return {
        view: "breakdown",
        metric: need.metric,
        dimensions: mergedFor.get(needSignature(need))!.dimensions,
      };
  }
}

export function planTenantRequests(
  config: TenantLensConfig,
  bucket: MetricBucket
): TenantRequestPlan {
  const needs = config.sections.flatMap((section) =>
    sectionNeeds(section, bucket)
  );
  const mergedFor = mergeBreakdowns(needs);
  const slots: Slot[] = [];
  const slotIndex = new Map<string, number>();
  const consumerSlot = new Map<string, number>();
  for (const need of needs) {
    const sig = needSignature(need);
    if (consumerSlot.has(sig)) continue;
    const slot = slotFor(need, mergedFor);
    const key = slotSignature(slot);
    let index = slotIndex.get(key);
    if (index == null) {
      index = slots.push(slot) - 1;
      slotIndex.set(key, index);
    }
    consumerSlot.set(sig, index);
  }

  const orderedSlots = [...slots.keys()].sort((a, b) => {
    const rank = (i: number) => (slots[i].view === "period" ? 0 : 1);
    return rank(a) - rank(b) || a - b;
  });
  const collections: number[][] = [];
  const halves: number[] = [];
  const placement = new Map<number, NeedLocation | "halves">();
  for (const index of orderedSlots) {
    const slot = slots[index];
    if (slot.halves) {
      const conflict = halves.some(
        (other) => slots[other].metric === slot.metric && slots[other].view === slot.view
      );
      if (conflict) {
        throw new Error(
          `Tenant lens config needs two different ${slot.view} views of ${slot.metric} per half-window — not representable in one halves request`
        );
      }
      halves.push(index);
      placement.set(index, "halves");
      continue;
    }
    let target = collections.findIndex(
      (members) =>
        !members.some(
          (other) => slots[other].metric === slot.metric && slots[other].view === slot.view
        )
    );
    if (target < 0) target = collections.push([]) - 1;
    collections[target].push(index);
    placement.set(index, { at: "collection", index: target });
  }

  const toConfig = (members: number[]): MetricCollectionConfig => {
    const byMetric = new Map<string, number[]>();
    for (const index of members) {
      const got = byMetric.get(slots[index].metric) ?? [];
      got.push(index);
      byMetric.set(slots[index].metric, got);
    }
    return {
      metrics: [...byMetric.entries()].map(([key, indexes]) => ({
        key,
        views: indexes.map((index) => {
          const slot = slots[index];
          switch (slot.view) {
            case "period":
              return { view: "period" as const };
            case "histogram":
              return { view: "histogram" as const };
            case "timeseries":
              return {
                view: "timeseries" as const,
                bucket: slot.bucket ?? "auto",
                ...(slot.dimensions ? { dimensions: slot.dimensions } : {}),
                ...(slot.groupLimit ? { groupLimit: slot.groupLimit } : {}),
              };
            case "breakdown":
              return {
                view: "breakdown" as const,
                dimensions: slot.dimensions ?? [],
              };
          }
        }),
      })),
    };
  };

  return {
    collections: collections.length ? collections.map(toConfig) : [{ metrics: [] }],
    halves: toConfig(halves),
    locate(need) {
      const index = consumerSlot.get(needSignature(need));
      if (index == null) return undefined;
      const placed = placement.get(index);
      if (placed == null) return undefined;
      if (placed === "halves") {
        return need.view === "breakdown" && need.window
          ? { at: need.window }
          : undefined;
      }
      return placed;
    },
  };
}
