import { QueryClient } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";

import * as identityClient from "@/api/identity-client";
import { settledVisibleIds } from "./visible-roster";

vi.mock("@/api/identity-client");

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";

describe("settledVisibleIds", () => {
  it("waits for a pending roster query and returns the listed ids", async () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    let release: (() => void) | undefined;
    const pending = new Promise<{ items: { person_id: string }[]; next_cursor: null }>((resolve) => {
      release = () => resolve({ items: [{ person_id: ANN }], next_cursor: null });
    });
    vi.mocked(identityClient.listPeople).mockImplementation(() => pending as never);
    void queryClient.prefetchQuery({
      queryKey: ["identity", "visible-roster", "session"],
      queryFn: async ({ signal }) => {
        const answered = await identityClient.listPeople({ limit: 500 }, signal);
        return answered.items;
      },
    });

    const waiting = settledVisibleIds(queryClient);
    release?.();
    await expect(waiting).resolves.toEqual(new Set([ANN]));
  });

  it("reads the roster when no query is in the cache", async () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    vi.mocked(identityClient.listPeople).mockResolvedValue({
      items: [{ person_id: ANN }],
      next_cursor: null,
    } as never);

    await expect(settledVisibleIds(queryClient)).resolves.toEqual(new Set([ANN]));
  });
});
