import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@/api/fetch-with-auth", () => ({ fetchWithAuth: vi.fn() }));

import { fetchWithAuth } from "@/api/fetch-with-auth";
import { fetchScoreDetail, fetchScoreList } from "./scoring-client";

const reply = (status: number, body: unknown) => new Response(JSON.stringify(body), { status });

afterEach(() => vi.mocked(fetchWithAuth).mockReset());

describe("scoring client", () => {
  it("reads the list for one role and returns nothing when no run is published", async () => {
    vi.mocked(fetchWithAuth).mockResolvedValueOnce(reply(200, { people: [] }));
    await fetchScoreList("00000000-0000-4000-8000-0000000000a1");
    expect(vi.mocked(fetchWithAuth).mock.calls[0]![0]).toMatch(/\/scoring\?role=/);

    vi.mocked(fetchWithAuth).mockResolvedValueOnce(reply(404, {}));
    expect(await fetchScoreList()).toBeNull();
  });

  it("fails for an unknown role instead of returning nothing", async () => {
    vi.mocked(fetchWithAuth).mockResolvedValueOnce(reply(404, { context: { resource_name: "role" } }));
    await expect(fetchScoreList("00000000-0000-4000-8000-0000000000a1")).rejects.toMatchObject({ status: 404 });

    vi.mocked(fetchWithAuth).mockResolvedValueOnce(reply(404, {}));
    await expect(fetchScoreList("00000000-0000-4000-8000-0000000000a1")).rejects.toMatchObject({ status: 404 });
  });

  it("returns nothing for a role when no run is published", async () => {
    vi.mocked(fetchWithAuth).mockResolvedValueOnce(reply(404, { context: { resource_name: "scoring" } }));
    expect(await fetchScoreList("00000000-0000-4000-8000-0000000000a1")).toBeNull();
  });

  it("reads one person's score in a role", async () => {
    vi.mocked(fetchWithAuth).mockResolvedValue(reply(200, { person: { person_id: "p" } }));
    await fetchScoreDetail("p 1", "00000000-0000-4000-8000-0000000000a1");
    expect(vi.mocked(fetchWithAuth).mock.calls[0]![0]).toMatch(/person=p%201&role=/);
  });
});
