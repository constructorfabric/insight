import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type {
  MetricResultsRequest,
  MetricResultsResponse,
} from "@/api/metric-results-client";
import { listMetricDefinitions } from "@/api/metric-definitions-client";
import { queryMetricResults } from "@/api/metric-results-client";
import {
  entityChunkSize,
  type MetricCollectionConfig,
} from "@/lib/metrics/collection";
import {
  collectionSetPending,
  useMetricCollection,
  useMetricCollectionSet,
  useUnattributedShares,
  type MetricCollectionResult,
} from "@/queries/metric-results";

vi.mock("@/api/metric-results-client", async (orig) => ({
  ...(await orig<typeof import("@/api/metric-results-client")>()),
  queryMetricResults: vi.fn(),
}));
vi.mock("@/api/metric-definitions-client", () => ({
  listMetricDefinitions: vi.fn(async () => ({ metrics: catalog })),
}));

const mock = vi.mocked(queryMetricResults);

type CatalogEntry = {
  metric_key: string;
  is_enabled: boolean;
  schema_status: "ok" | "error" | "unchecked";
};
let catalog: CatalogEntry[] = [];
function offers(...keys: string[]) {
  catalog = keys.map((metric_key) => ({
    metric_key,
    is_enabled: true,
    schema_status: "ok",
  }));
}

function respond(req: MetricResultsRequest): MetricResultsResponse {
  if (req.entity.type !== "person") throw new Error("person request expected");
  const ids = req.entity.ids;

  return {
    metrics: req.metrics.map((m) => ({
      metric_key: m.metric_key,
      label: m.metric_key,
      unit: null,
      format: "integer",
      direction: "higher_is_better",
      computation: "sum",
      views: m.views.map((v) =>
        v.view === "unattributed"
          ? { view: "unattributed" as const, value: 4 }
          : v.view === "peer"
          ? {
              view: "peer",
              values: ids.map((id) => ({
                entity_id: id,
                target_value: 1,
                p25: 0,
                median: 1,
                p75: 2,
                min: 0,
                max: 3,
                n: 10,
              })),
            }
          : {
              view: "period",
              values: ids.map((id) => ({
                entity_id: id,
                value: 1,
                ...(req.compare_to ? { compare_to: 10 } : {}),
              })),
            },
      ),
    })),
  };
}

function wrapper() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: 0 } },
  });
  return ({ children }: { children: ReactNode }) =>
    createElement(QueryClientProvider, { client }, children);
}

const COLLECTION: MetricCollectionConfig = {
  metrics: [{ key: "m", views: [{ view: "period" }, { view: "peer" }] }],
};
const ENTITY = { type: "person" as const, ids: ["me@x.com"] };
const RANGE = { from: "2026-06-01", to: "2026-06-30" };

describe("useMetricCollection", () => {
  beforeEach(() => {
    mock.mockReset();
    mock.mockImplementation(async (req) => respond(req));
    offers("m", "other");
  });

  it("asks only for metrics this installation's catalog offers", async () => {
    offers("m");
    const withUnknown: MetricCollectionConfig = {
      metrics: [
        { key: "m", views: [{ view: "period" }] },
        { key: "tasks.closed_task", views: [{ view: "period" }] },
      ],
    };
    const { result } = renderHook(
      () => useMetricCollection(withUnknown, ENTITY, RANGE),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.isPending).toBe(false));
    expect(mock).toHaveBeenCalledTimes(1);
    expect(mock.mock.calls[0]![0].metrics.map((m) => m.metric_key)).toEqual(["m"]);
    expect(result.current.byKey.get("m")).toBeDefined();
    expect(result.current.byKey.get("tasks.closed_task")).toBeUndefined();
  });

  it.each([
    { state: "a disabled", entry: { is_enabled: false }, asked: ["m"] },
    { state: "a schema-error", entry: { schema_status: "error" }, asked: ["m"] },
    { state: "an unchecked", entry: { schema_status: "unchecked" }, asked: ["m", "other"] },
  ] as const)("asks for $state metric only when the backend would serve it", async ({ entry, asked }) => {
    offers("m", "other");
    catalog = catalog.map((c) => (c.metric_key === "other" ? { ...c, ...entry } : c));
    const both: MetricCollectionConfig = {
      metrics: [
        { key: "m", views: [{ view: "period" }] },
        { key: "other", views: [{ view: "period" }] },
      ],
    };
    const { result } = renderHook(
      () => useMetricCollection(both, ENTITY, RANGE),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.isPending).toBe(false));
    expect(mock.mock.calls[0]![0].metrics.map((m) => m.metric_key)).toEqual(asked);
  });

  it("makes no request at all when the catalog offers none of the collection", async () => {
    offers("something.else");
    const { result } = renderHook(
      () => useMetricCollection(COLLECTION, ENTITY, RANGE),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.isPending).toBe(false));
    expect(mock).not.toHaveBeenCalled();
    expect(result.current.isError).toBe(false);
  });

  it("sends nothing while the catalog is still loading", async () => {
    vi.mocked(listMetricDefinitions).mockReturnValueOnce(new Promise(() => {}));
    const { result } = renderHook(
      () => useMetricCollection(COLLECTION, ENTITY, RANGE),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(listMetricDefinitions).toHaveBeenCalled());
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(result.current.isPending).toBe(true);
    expect(mock).not.toHaveBeenCalled();
  });

  it("asks for every metric, filters included, when the catalog cannot be read", async () => {
    vi.mocked(listMetricDefinitions).mockRejectedValueOnce(new Error("down"));
    const unchecked: MetricCollectionConfig = {
      metrics: [
        {
          key: "m",
          filters: [{ dimension: "repository", values: ["src:acme/api"] }],
          views: [{ view: "period" }],
        },
        { key: "tasks.closed_task", views: [{ view: "period" }] },
      ],
    };
    const { result } = renderHook(
      () => useMetricCollection(unchecked, ENTITY, RANGE),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.isPending).toBe(false));
    expect(mock).toHaveBeenCalledTimes(1);
    expect(mock.mock.calls[0]![0].metrics.map((m) => m.metric_key)).toEqual([
      "m",
      "tasks.closed_task",
    ]);
  });

  it("normalizes the current result and asks for no comparison by default", async () => {
    const { result } = renderHook(
      () => useMetricCollection(COLLECTION, ENTITY, RANGE),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.isPending).toBe(false));
    expect(result.current.byKey.get("m")?.period?.values).toHaveLength(1);
    expect(result.current.previousByKey).toBeNull();
    expect(mock).toHaveBeenCalledTimes(1);
  });

  it("keeps absence context tied to the selected period", async () => {
    const context = { person_id: ENTITY.ids[0]!, period_overlap: true, compare_to_overlap: null };
    mock.mockImplementation(async (request) => ({
      ...respond(request),
      absence_context: request.period.from === RANGE.from ? [context] : [],
    }));
    const { result, rerender } = renderHook(
      (range) => useMetricCollection(COLLECTION, ENTITY, range),
      { wrapper: wrapper(), initialProps: RANGE },
    );
    await waitFor(() => expect(result.current.isPending).toBe(false));
    expect(result.current.byKey.get("m")?.absenceContext?.get(ENTITY.ids[0]!)).toEqual(context);
    rerender({ from: "2026-07-01", to: "2026-07-31" });
    await waitFor(() => expect(result.current.isPending).toBe(false));
    expect(result.current.byKey.get("m")?.absenceContext).toBeUndefined();
  });

  it("serves the comparison window inside the same request", async () => {
    const { result } = renderHook(
      () => useMetricCollection(COLLECTION, ENTITY, RANGE, {
        compareTo: { from: "2026-05-01", to: "2026-05-30" },
      }),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.isPending).toBe(false));

    expect(mock).toHaveBeenCalledTimes(1);
    expect(mock.mock.calls[0]![0].compare_to).toEqual({
      from: "2026-05-01",
      to: "2026-05-30",
    });
    expect(
      result.current.previousByKey?.get("m")?.period?.values[0]?.value,
    ).toBe(10);
  });

  it("reads an explicit comparison window back through previousByKey", async () => {
    const compareTo = { from: "2026-05-01", to: "2026-05-15" };
    const { result } = renderHook(
      () => useMetricCollection(COLLECTION, ENTITY, RANGE, { compareTo }),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.isPending).toBe(false));

    expect(mock).toHaveBeenCalledTimes(1);
    expect(mock.mock.calls[0]![0].compare_to).toEqual(compareTo);
    expect(result.current.previousByKey?.get("m")?.period?.values[0]?.value).toBe(10);
    expect(result.current.previousByKey?.get("m")?.peer).toBeUndefined();
  });

  it("surfaces errors and leaves byKey empty", async () => {
    mock.mockRejectedValue(new Error("request failed"));
    const { result } = renderHook(
      () => useMetricCollection(COLLECTION, ENTITY, RANGE),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(result.current.byKey.size).toBe(0);
  });

  it("does not fetch for an empty entity set", async () => {
    const { result } = renderHook(
      () => useMetricCollection(COLLECTION, { type: "person", ids: [] }, RANGE),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.isPending).toBe(false));
    expect(mock).not.toHaveBeenCalled();
  });
});

describe("useUnattributedShares", () => {
  beforeEach(() => {
    mock.mockReset();
    mock.mockImplementation(async (req) => respond(req));
    offers("m");
  });

  it("reads each metric's share through the one person it is anchored on", async () => {
    const { result } = renderHook(
      () => useUnattributedShares(["m"], "me@x.com", RANGE),
      { wrapper: wrapper() },
    );

    await waitFor(() => expect(result.current.byKey.get("m")).toBe(4));
    expect(mock.mock.calls[0]![0].entity).toEqual({ type: "person", ids: ["me@x.com"] });
  });

  it("asks nothing without an anchor", async () => {
    const { result } = renderHook(
      () => useUnattributedShares(["m"], null, RANGE),
      { wrapper: wrapper() },
    );

    await waitFor(() => expect(result.current.isPending).toBe(false));
    expect(result.current.byKey.size).toBe(0);
    expect(mock).not.toHaveBeenCalled();
  });
});

describe("useMetricCollectionSet", () => {
  beforeEach(() => {
    mock.mockReset();
    mock.mockImplementation(async (req) => respond(req));
    offers("m", "other");
  });

  it("holds every request until the catalog answers, then drops unknown keys", async () => {
    offers("m");
    const { result } = renderHook(
      () =>
        useMetricCollectionSet(
          [
            { key: "g", collection: COLLECTION },
            {
              key: "unavailable",
              collection: {
                metrics: [{ key: "nope", views: [{ view: "period" }] }],
              },
            },
          ],
          ENTITY,
          RANGE,
        ),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(collectionSetPending(result.current)).toBe(false));
    expect(mock).toHaveBeenCalledTimes(1);
    expect(mock.mock.calls[0]![0].metrics.map((m) => m.metric_key)).toEqual(["m"]);
    expect(result.current.get("g")?.byKey.get("m")).toBeDefined();
  });

  it("splits a large roster into chunks and merges them into one result", async () => {
    const ids = Array.from({ length: 3000 }, (_, i) => `p${i}@x.com`);
    const { result } = renderHook(
      () =>
        useMetricCollectionSet(
          [{ key: "g", collection: COLLECTION }],
          { type: "person", ids },
          RANGE,
        ),
      { wrapper: wrapper() },
    );
    await waitFor(() =>
      expect(result.current.get("g")?.isPending).toBe(false),
    );
    const chunkSize = entityChunkSize(COLLECTION);
    expect(chunkSize).not.toBeNull();
    expect(mock).toHaveBeenCalledTimes(Math.ceil(ids.length / chunkSize!));
    expect(result.current.get("g")?.byKey.get("m")?.period?.values).toHaveLength(
      3000,
    );
  });

  it("aggregates refetch across a collection's chunks", async () => {
    const ids = Array.from({ length: 3000 }, (_, i) => `p${i}@x.com`);
    const { result } = renderHook(
      () =>
        useMetricCollectionSet(
          [{ key: "g", collection: COLLECTION }],
          { type: "person", ids },
          RANGE,
        ),
      { wrapper: wrapper() },
    );
    await waitFor(() =>
      expect(result.current.get("g")?.isPending).toBe(false),
    );
    mock.mockClear();
    result.current.get("g")?.refetch();
    await waitFor(() => expect(mock).toHaveBeenCalledTimes(3));
  });

  it("serves a tenant entity as one unchunked id-less request", async () => {
    mock.mockImplementation(async (req) => ({
      metrics: req.metrics.map((m) => ({
        metric_key: m.metric_key,
        label: m.metric_key,
        unit: null,
        format: "integer" as const,
        direction: "higher_is_better" as const,
        computation: "sum" as const,
        views: [
          {
            view: "period" as const,
            values: [{ entity_id: "tenant-1", value: 7 }],
          },
        ],
      })),
    }));
    const { result } = renderHook(
      () =>
        useMetricCollectionSet(
          [
            {
              key: "g",
              collection: {
                metrics: [{ key: "m", views: [{ view: "period" }] }],
              },
            },
          ],
          { type: "tenant" },
          RANGE,
        ),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(result.current.get("g")?.isPending).toBe(false));
    expect(mock).toHaveBeenCalledTimes(1);
    expect(mock.mock.calls[0]![0].entity).toEqual({ type: "tenant" });
    expect(
      result.current.get("g")?.byKey.get("m")?.period?.values,
    ).toEqual([{ entity_id: "tenant-1", value: 7 }]);
  });
});

describe("collectionSetPending", () => {
  const r = (isPending: boolean): MetricCollectionResult => ({
    byKey: new Map(),
    previousByKey: null,
    isPending,
    isFetching: false,
    isError: false,
    refetch: vi.fn(),
  });
  it("is true when any collection in the set still has no data", () => {
    expect(collectionSetPending(new Map([["a", r(false)], ["b", r(true)]]))).toBe(true);
  });
  it("is false when every collection has settled", () => {
    expect(collectionSetPending(new Map([["a", r(false)], ["b", r(false)]]))).toBe(false);
    expect(collectionSetPending(new Map())).toBe(false);
  });
});

describe("a disabled collection has nothing to retry", () => {
  beforeEach(() => {
    mock.mockReset();
    mock.mockImplementation((req: MetricResultsRequest) =>
      Promise.resolve(respond(req)),
    );
  });

  it("sends nothing while the entity list is empty", () => {
    renderHook(
      () => useMetricCollection(COLLECTION, { type: "person", ids: [] }, RANGE),
      { wrapper: wrapper() },
    );
    expect(mock).not.toHaveBeenCalled();
  });

  it("ignores refetch instead of posting an entity-less request", async () => {
    const { result } = renderHook(
      () => useMetricCollection(COLLECTION, { type: "person", ids: [] }, RANGE),
      { wrapper: wrapper() },
    );

    result.current.refetch();

    await new Promise((r) => setTimeout(r, 20));
    expect(mock).not.toHaveBeenCalled();
  });

  it("ignores refetch on a set of chunked collections too", async () => {
    const { result } = renderHook(
      () =>
        useMetricCollectionSet(
          [{ key: "g", collection: COLLECTION }],
          { type: "person", ids: [] },
          RANGE,
        ),
      { wrapper: wrapper() },
    );

    result.current.get("g")?.refetch();

    await new Promise((r) => setTimeout(r, 20));
    expect(mock).not.toHaveBeenCalled();
  });

  it("still retries once there is something to ask for", async () => {
    const { result } = renderHook(
      () =>
        useMetricCollection(COLLECTION, { type: "person", ids: ["a@x"] }, RANGE),
      { wrapper: wrapper() },
    );
    await waitFor(() => expect(mock).toHaveBeenCalledTimes(1));

    result.current.refetch();
    await waitFor(() => expect(mock).toHaveBeenCalledTimes(2));
  });

  it("does not carry a failure across into a resolved roster", async () => {
    mock.mockRejectedValue(new Error("400 invalid_argument"));
    const { result, rerender } = renderHook(
      ({ ids }: { ids: string[] }) =>
        useMetricCollection(COLLECTION, { type: "person", ids }, RANGE),
      { wrapper: wrapper(), initialProps: { ids: ["a@x"] } },
    );
    await waitFor(() => expect(result.current.isError).toBe(true));

    mock.mockImplementation((req: MetricResultsRequest) =>
      Promise.resolve(respond(req)),
    );
    rerender({ ids: ["a@x", "b@x"] });
    await waitFor(() => expect(result.current.isError).toBe(false));
  });
});
