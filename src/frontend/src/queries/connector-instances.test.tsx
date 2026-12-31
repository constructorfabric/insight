import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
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

import { createConnectorInstanceMocks } from "@/mocks/connector-instances";

import {
  HEALTH_KEY,
  useConnectorCatalog,
  useConnectorInstance,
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

const GITHUB_ROW = {
  connector: "github",
  source_id: "github-example-corp",
};
const PARTS = ["summary", "schedule", "syncs"];

function clientWithHealth() {
  const client = newClient();
  for (const part of PARTS) client.setQueryData([...HEALTH_KEY, part], {});
  return client;
}

const invalidated = (client: QueryClient) =>
  PARTS.filter(
    (part) => client.getQueryState([...HEALTH_KEY, part])?.isInvalidated
  );

const GITHUB = {
  connector: "github",
  display_name: "Example Lab",
  fields: {
    github_token: "example-token",
    github_organizations: ["example-org"],
    github_start_date: "2026-01-01",
  },
};

const onGone = () => {};

describe("connector instance hooks", () => {
  it("refresh the summary after a save, not the schedules or syncs", async () => {
    const client = clientWithHealth();
    const { result } = renderHook(() => useSaveConnectorInstance(), {
      wrapper: wrapper(client),
    });

    await act(() =>
      result.current.mutateAsync({ kind: "create", body: GITHUB })
    );

    expect(invalidated(client)).toEqual(["summary"]);
  });

  it("refresh all of the health after a removal", async () => {
    const client = clientWithHealth();
    const { result } = renderHook(
      () => ({
        instance: useConnectorInstance(GITHUB_ROW, onGone),
        remove: useRemoveConnectorInstance(),
      }),
      { wrapper: wrapper(client) }
    );
    await waitFor(() => expect(result.current.instance.data).toBeDefined());

    await act(() =>
      result.current.remove.mutateAsync(result.current.instance.data!)
    );

    expect(invalidated(client)).toEqual(PARTS);
  });

  it("read the catalog", async () => {
    const { result } = renderHook(() => useConnectorCatalog(), {
      wrapper: wrapper(),
    });

    await waitFor(() => expect(result.current.data?.length).toBeGreaterThan(0));
    expect(result.current.data?.map((entry) => entry.name)).toContain("github");
  });

  it("forget the fields of an instance once no dialog shows it", async () => {
    const client = newClient();
    const { result, unmount } = renderHook(
      () => useConnectorInstance(GITHUB_ROW, onGone),
      { wrapper: wrapper(client) }
    );
    await waitFor(() =>
      expect(result.current.data?.fields).toHaveProperty("github_organizations")
    );

    unmount();

    await waitFor(() => expect(client.getQueryCache().getAll()).toEqual([]));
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
});
