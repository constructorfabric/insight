import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/api/scoring-client", () => ({
  fetchScoreList: vi.fn(),
  fetchScoreDetail: vi.fn(),
}));

import * as client from "@/api/scoring-client";
import { useScoreDetail, useScoreList } from "@/queries/scoring";

const mockList = vi.mocked(client.fetchScoreList);
const mockDetail = vi.mocked(client.fetchScoreDetail);

function wrapper() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: 0 } },
  });
  return ({ children }: { children: ReactNode }) =>
    createElement(QueryClientProvider, { client: qc }, children);
}

beforeEach(() => {
  mockList.mockReset();
  mockDetail.mockReset();
});

describe("useScoreList", () => {
  it("serves the list the client reads", async () => {
    mockList.mockResolvedValue(null);

    const { result } = renderHook(() => useScoreList(), { wrapper: wrapper() });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(result.current.data).toBeNull();
    expect(mockList).toHaveBeenCalledTimes(1);
  });
});

describe("useScoreDetail", () => {
  it("reads the named person's score", async () => {
    mockDetail.mockResolvedValue({ run_id: "run-1" } as Awaited<
      ReturnType<typeof client.fetchScoreDetail>
    >);

    const { result } = renderHook(() => useScoreDetail("p-1"), {
      wrapper: wrapper(),
    });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(mockDetail).toHaveBeenCalledWith("p-1");
    expect(result.current.data).toEqual({ run_id: "run-1" });
  });

  it("reads a named role as its own request", async () => {
    const role = "00000000-0000-4000-8000-0000000000a2";
    mockDetail.mockResolvedValue({ run_id: "run-1" } as Awaited<
      ReturnType<typeof client.fetchScoreDetail>
    >);

    const { result } = renderHook(() => useScoreDetail("p-1", role), {
      wrapper: wrapper(),
    });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(mockDetail).toHaveBeenCalledWith("p-1", role);
  });

  it("reads nothing until a person is named", () => {
    const { result } = renderHook(() => useScoreDetail(undefined), {
      wrapper: wrapper(),
    });

    expect(result.current.fetchStatus).toBe("idle");
    expect(mockDetail).not.toHaveBeenCalled();
  });
});
