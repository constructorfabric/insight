import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { http } from "msw";
import { setupServer } from "msw/node";
import type { ReactNode } from "react";
import {
  afterAll,
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";

vi.mock("@/api/fetch-with-auth", () => ({
  fetchWithAuth: (input: string, init?: RequestInit) =>
    fetch(new URL(input, window.location.origin), init),
}));
vi.mock("@/auth/use-auth", () => ({ useAuth: () => ({ session: null }) }));

import type { ConnectorInstance } from "@/api/connector-instances-client";
import { CONNECTORS_BASE } from "@/api/connectors-client";
import { createConnectorInstanceMocks } from "@/mocks/connector-instances";

import {
  HEALTH_KEY,
  useConnectorCatalog,
  useConnectorInstances,
  useRemoveConnectorInstance,
  useSaveConnectorInstance,
} from "./connector-instances";

let mocks = createConnectorInstanceMocks();
const server = setupServer();
beforeAll(() => server.listen({ onUnhandledRequest: "error" }));
beforeEach(() => {
  mocks = createConnectorInstanceMocks();
  server.use(...mocks.handlers);
});
afterEach(() => {
  server.resetHandlers();
  vi.useRealTimers();
});
afterAll(() => server.close());

const newClient = () =>
  new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });

function wrapper(client = newClient()) {
  return ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
}

function useList() {
  return {
    list: useConnectorInstances(),
    save: useSaveConnectorInstance(),
    remove: useRemoveConnectorInstance(),
  };
}

const stateOf = (rows: ConnectorInstance[] | undefined, name: string) =>
  rows?.find((row) => row.display_name === name)?.status.state;

const GITHUB = {
  connector: "github",
  display_name: "Example Lab",
  fields: {
    github_token: "example-token",
    github_organizations: ["example-org"],
    github_start_date: "2026-01-01",
  },
};

describe("connector instance hooks", () => {
  it("refresh the summary after a save, not the schedules or syncs", async () => {
    const client = newClient();
    const parts = ["summary", "schedule", "syncs"];
    for (const part of parts) client.setQueryData([...HEALTH_KEY, part], {});
    const { result } = renderHook(() => useList(), {
      wrapper: wrapper(client),
    });
    await waitFor(() => expect(result.current.list.data).toBeDefined());

    await act(() =>
      result.current.save.mutateAsync({ kind: "create", body: GITHUB })
    );

    expect(
      parts.map(
        (part) => client.getQueryState([...HEALTH_KEY, part])?.isInvalidated
      )
    ).toEqual([true, false, false]);
  });

  it("read the catalog", async () => {
    const { result } = renderHook(() => useConnectorCatalog(), {
      wrapper: wrapper(),
    });

    await waitFor(() => expect(result.current.data?.length).toBeGreaterThan(0));
    expect(result.current.data?.map((entry) => entry.name)).toContain("github");
  });

  it("read the states again by themselves while a row is checking", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { result } = renderHook(() => useList(), { wrapper: wrapper() });
    await waitFor(() => expect(result.current.list.data).toBeDefined());
    await act(() =>
      result.current.save.mutateAsync({ kind: "create", body: GITHUB })
    );
    await waitFor(() =>
      expect(stateOf(result.current.list.data, GITHUB.display_name)).toBe(
        "checking"
      )
    );

    mocks.finishChecks();
    await act(() => vi.advanceTimersByTimeAsync(6_000));

    await waitFor(() =>
      expect(stateOf(result.current.list.data, GITHUB.display_name)).toBe(
        "working"
      )
    );
  });

  it("stop reading the states once no row is checking", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let reads = 0;
    server.use(
      http.get(`${CONNECTORS_BASE}/connectors`, () => {
        reads += 1;
      })
    );
    const { result } = renderHook(() => useConnectorInstances(), {
      wrapper: wrapper(),
    });
    await waitFor(() => expect(result.current.data).toBeDefined());

    await act(() => vi.advanceTimersByTimeAsync(60_000));

    expect(reads).toBe(1);
  });

  it("show a new instance as checking at once, before the list is read again", async () => {
    const { result } = renderHook(() => useList(), { wrapper: wrapper() });
    await waitFor(() => expect(result.current.list.data).toBeDefined());
    server.use(
      http.get(`${CONNECTORS_BASE}/connectors`, () => new Promise(() => {}))
    );

    await act(() =>
      result.current.save.mutateAsync({ kind: "create", body: GITHUB })
    );

    await waitFor(() =>
      expect(stateOf(result.current.list.data, GITHUB.display_name)).toBe(
        "checking"
      )
    );
  });

  it("send a change against the revision the admin saw", async () => {
    const { result } = renderHook(() => useList(), { wrapper: wrapper() });
    await waitFor(() => expect(result.current.list.data).toBeDefined());
    const jira = result.current.list.data?.find(
      (row) => row.source_id === "github-example-corp"
    );
    if (!jira) throw new Error("no github row");

    await act(() =>
      result.current.save.mutateAsync({
        kind: "change",
        instance: jira,
        body: { display_name: "Example Tracker" },
      })
    );

    await waitFor(() =>
      expect(
        result.current.list.data?.find(
          (row) => row.source_id === "github-example-corp"
        )
      ).toMatchObject({
        display_name: "Example Tracker",
        status: { state: "checking" },
      })
    );
  });

  it("forget the saved fields once nothing shows the save", async () => {
    const client = newClient();
    const { result, unmount } = renderHook(() => useSaveConnectorInstance(), {
      wrapper: wrapper(client),
    });

    await act(() =>
      result.current.mutateAsync({ kind: "create", body: GITHUB })
    );
    unmount();

    await waitFor(() => expect(client.getMutationCache().getAll()).toEqual([]));
  });

  it("drop a removed instance from the list", async () => {
    const { result } = renderHook(() => useList(), { wrapper: wrapper() });
    await waitFor(() => expect(result.current.list.data).toBeDefined());
    const jira = result.current.list.data?.find(
      (row) => row.source_id === "github-example-corp"
    );
    if (!jira) throw new Error("no github row");

    await act(() => result.current.remove.mutateAsync(jira));

    await waitFor(() =>
      expect(
        result.current.list.data?.some(
          (row) => row.source_id === "github-example-corp"
        )
      ).toBe(false)
    );
  });
});
