import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { fetchRelease } from "./release-client";

const RELEASE = { version: "1.2.3", build: "2026.01.01.00.00-abc1234" };

const fetchMock = () => globalThis.fetch as ReturnType<typeof vi.fn>;

function answer(status: number, body: string, contentType: string): Response {
  return new Response(body, {
    status,
    headers: { "Content-Type": contentType },
  });
}

function json(status: number, body: unknown): Response {
  return answer(status, JSON.stringify(body), "application/json");
}

beforeEach(() => {
  vi.stubGlobal("fetch", vi.fn());
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("fetchRelease", () => {
  it("reads the installed version and build from the SPA's own origin", async () => {
    fetchMock().mockResolvedValueOnce(json(200, RELEASE));

    await expect(fetchRelease()).resolves.toEqual(RELEASE);
    expect(fetchMock().mock.calls[0]?.[0]).toBe("/release/release.json");
  });

  it.each<[string, () => Response]>([
    [
      "a missing file",
      () => answer(404, "<html>404 Not Found</html>", "text/html"),
    ],
    ["an error status, whatever its body", () => json(503, RELEASE)],
    [
      "the app page a server answers for any path",
      () => answer(200, "<!doctype html><title>Insight</title>", "text/html"),
    ],
    ["a body that is not an object", () => json(200, "1.2.3")],
    ["a null body", () => json(200, null)],
    ["a missing version", () => json(200, { build: RELEASE.build })],
    ["a missing build", () => json(200, { version: RELEASE.version })],
    ["an empty version", () => json(200, { ...RELEASE, version: "" })],
    ["a blank build", () => json(200, { ...RELEASE, build: "  " })],
    [
      "a version that is not a string",
      () => json(200, { ...RELEASE, version: 1.2 }),
    ],
    [
      "a build that is not a string",
      () => json(200, { ...RELEASE, build: ["abc1234"] }),
    ],
  ])("answers no release for %s", async (_case, response) => {
    fetchMock().mockResolvedValueOnce(response());

    await expect(fetchRelease()).resolves.toBeNull();
  });
});
