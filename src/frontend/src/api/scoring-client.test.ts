import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/api/fetch-with-auth", () => ({ fetchWithAuth: vi.fn() }));

import { fetchWithAuth } from "@/api/fetch-with-auth";

import { BASE, CustomApiError } from "./custom-client";
import { fetchScoreDetail, fetchScoreList } from "./scoring-client";

const mockFetch = fetchWithAuth as unknown as ReturnType<typeof vi.fn>;

function response(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
  } as unknown as Response;
}

beforeEach(() => {
  mockFetch.mockReset();
});

describe("fetchScoreList", () => {
  it("reads the latest run of the caller's people", async () => {
    mockFetch.mockResolvedValueOnce(response({ run_id: "run-1", people: [] }));

    const list = await fetchScoreList();

    expect(mockFetch).toHaveBeenCalledWith(`${BASE}/scoring`);
    expect(list).toEqual({ run_id: "run-1", people: [] });
  });

  it("answers null when no run exists yet", async () => {
    mockFetch.mockResolvedValueOnce(response({ detail: "no run" }, 404));

    await expect(fetchScoreList()).resolves.toBeNull();
  });

  it("raises a refusal other than a missing run", async () => {
    mockFetch.mockResolvedValueOnce(response({ detail: "denied" }, 403));

    await expect(fetchScoreList()).rejects.toBeInstanceOf(CustomApiError);
  });
});

describe("fetchScoreDetail", () => {
  it("names the person in the query string", async () => {
    mockFetch.mockResolvedValueOnce(response({ run_id: "run-1" }));

    const detail = await fetchScoreDetail("a b/c");

    expect(mockFetch).toHaveBeenCalledWith(`${BASE}/scoring?person=a%20b%2Fc`);
    expect(detail).toEqual({ run_id: "run-1" });
  });

  it("raises a missing person rather than answering an empty score", async () => {
    mockFetch.mockResolvedValueOnce(response({ detail: "not visible" }, 404));

    await expect(fetchScoreDetail("p-1")).rejects.toBeInstanceOf(CustomApiError);
  });
});
