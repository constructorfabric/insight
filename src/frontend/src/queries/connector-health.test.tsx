import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const session = vi.hoisted(() => ({ value: "scope-a" as string }));
vi.mock("@/auth/use-auth", () => ({
  useAuth: () => ({ session: session.value }),
}));
vi.mock("@/auth/session-scope", () => ({
  sessionAuthorizationScope: (value: unknown) => value as string,
}));
vi.mock("@/api/connector-health-client", () => ({
  getConnectorHealth: vi.fn(),
  getConnectorSyncs: vi.fn(),
  requestConnectorSync: vi.fn(),
}));

import * as client from "@/api/connector-health-client";
import {
  useConnectorHealth,
  useConnectorSyncAction,
  useConnectorSyncs,
} from "@/queries/connector-health";

const mockSummary = vi.mocked(client.getConnectorHealth);
const mockSyncs = vi.mocked(client.getConnectorSyncs);

function wrapper() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: 0 } },
  });
  return ({ children }: { children: ReactNode }) =>
    createElement(QueryClientProvider, { client: qc }, children);
}

const SUMMARY = {
  as_of: "2026-01-15T12:00:00.000Z",
  checked_at: "2026-01-15T11:59:00.000Z",
  typical_read_interval_ms: 900_000,
  history_available: true,
  connectors: [],
};

beforeEach(() => {
  mockSummary.mockReset();
  mockSyncs.mockReset();
  session.value = "scope-a";
});

describe("useConnectorHealth", () => {
  it("serves the recorded summary", async () => {
    mockSummary.mockResolvedValue(SUMMARY);

    const { result } = renderHook(() => useConnectorHealth(), {
      wrapper: wrapper(),
    });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(result.current.data).toEqual(SUMMARY);
  });

  it("surfaces a failure rather than an empty page", async () => {
    mockSummary.mockRejectedValue(new Error("refused"));

    const { result } = renderHook(() => useConnectorHealth(), {
      wrapper: wrapper(),
    });

    await waitFor(() => expect(result.current.isError).toBe(true));
  });
});

describe("the refresh while a connection check runs", () => {
  afterEach(() => vi.useRealTimers());

  it("reads the list each 5 seconds, and stops with the check", async () => {
    vi.useFakeTimers();
    const rowIn = (state: "checking" | "confirmed") => ({
      ...SUMMARY,
      sync_actions_available: true,
      connectors: [
        {
          connector: "example-git",
          title: "Example Git",
          configured: true,
          condition: { connection: { state } },
        },
      ],
    });
    mockSummary.mockResolvedValue(rowIn("checking"));
    renderHook(() => useConnectorHealth(), { wrapper: wrapper() });

    await act(() => vi.advanceTimersByTimeAsync(5_100));
    expect(mockSummary).toHaveBeenCalledTimes(2);

    mockSummary.mockResolvedValue(rowIn("confirmed"));
    await act(() => vi.advanceTimersByTimeAsync(5_100));
    expect(mockSummary).toHaveBeenCalledTimes(3);

    await act(() => vi.advanceTimersByTimeAsync(30_000));
    expect(mockSummary).toHaveBeenCalledTimes(3);
  });
});

describe("one session's answer is never served to another", () => {
  it("caches under a key that carries the authorization scope", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false, gcTime: Infinity } },
    });
    const wrap = ({ children }: { children: ReactNode }) =>
      createElement(QueryClientProvider, { client }, children);

    mockSummary.mockResolvedValue(SUMMARY);
    const first = renderHook(() => useConnectorHealth(), { wrapper: wrap });
    await waitFor(() => expect(first.result.current.isSuccess).toBe(true));

    session.value = "scope-b";
    const second = renderHook(() => useConnectorHealth(), { wrapper: wrap });
    await waitFor(() => expect(second.result.current.isSuccess).toBe(true));

    const keys = client
      .getQueryCache()
      .getAll()
      .map((query) => JSON.stringify(query.queryKey));
    expect(new Set(keys).size).toBe(2);
    expect(keys.some((key) => key.includes("scope-a"))).toBe(true);
    expect(keys.some((key) => key.includes("scope-b"))).toBe(true);
  });

  it("keys the per-connector window by scope as well", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false, gcTime: Infinity } },
    });
    const wrap = ({ children }: { children: ReactNode }) =>
      createElement(QueryClientProvider, { client }, children);

    mockSyncs.mockResolvedValue({ connector: "alpha", syncs: [], window: 50 });
    const first = renderHook(() => useConnectorSyncs({ connector: "alpha" }), { wrapper: wrap });
    await waitFor(() => expect(first.result.current.isSuccess).toBe(true));

    session.value = "scope-b";
    const second = renderHook(() => useConnectorSyncs({ connector: "alpha" }), { wrapper: wrap });
    await waitFor(() => expect(second.result.current.isSuccess).toBe(true));

    const keys = client
      .getQueryCache()
      .getAll()
      .map((query) => JSON.stringify(query.queryKey));
    expect(new Set(keys).size).toBe(2);
  });
});

describe("useConnectorSyncs", () => {
  it("does not ask for a window until a connector is chosen", () => {
    const { result } = renderHook(() => useConnectorSyncs(null), {
      wrapper: wrapper(),
    });

    expect(mockSyncs).not.toHaveBeenCalled();
    expect(result.current.fetchStatus).toBe("idle");
  });

  it("reads the chosen connector's window", async () => {
    const history = { connector: "alpha", syncs: [], window: 50 };
    mockSyncs.mockResolvedValue(history);

    const { result } = renderHook(() => useConnectorSyncs({ connector: "alpha" }), {
      wrapper: wrapper(),
    });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(mockSyncs).toHaveBeenCalledWith({ connector: "alpha" });
    expect(result.current.data).toEqual(history);
  });

  it("keys two installations of one connector apart", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false, gcTime: Infinity } },
    });
    const wrap = ({ children }: { children: ReactNode }) =>
      createElement(QueryClientProvider, { client }, children);

    mockSyncs.mockResolvedValue({ connector: "alpha", syncs: [], window: 50 });
    const first = renderHook(
      () =>
        useConnectorSyncs({
          connector: "alpha",
          tenant_id: "acme",
          source_id: "main",
        }),
      { wrapper: wrap },
    );
    await waitFor(() => expect(first.result.current.isSuccess).toBe(true));

    const second = renderHook(
      () =>
        useConnectorSyncs({
          connector: "alpha",
          tenant_id: "acme",
          source_id: "second",
        }),
      { wrapper: wrap },
    );
    await waitFor(() => expect(second.result.current.isSuccess).toBe(true));

    const keys = client
      .getQueryCache()
      .getAll()
      .map((query) => JSON.stringify(query.queryKey));
    expect(new Set(keys).size).toBe(2);
  });
});


describe("useConnectorSyncAction", () => {
  it("does not wait for an observed run again when another run replaces it", async () => {
    vi.mocked(client.requestConnectorSync).mockResolvedValueOnce({ sync_id: "first" });
    const instance = { connector: "example-tracker", source_id: "main" };
    const { result, rerender } = renderHook(
      (observedId: string | undefined) => useConnectorSyncAction(instance, observedId),
      { initialProps: undefined as string | undefined, wrapper: wrapper() }
    );

    await act(async () => {
      await result.current.mutateAsync({ kind: "start", requestId: "example-key" });
    });
    await waitFor(() => expect(result.current.awaitingObservation).toBe(true));

    rerender("first");
    expect(result.current.awaitingObservation).toBe(false);

    rerender("second");
    expect(result.current.awaitingObservation).toBe(false);
  });
});
