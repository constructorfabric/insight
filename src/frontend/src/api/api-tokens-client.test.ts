import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/api/fetch-with-auth", () => ({ fetchWithAuth: vi.fn() }));

import { fetchWithAuth } from "@/api/fetch-with-auth";

import {
  createApiToken,
  listApiTokens,
  revokeApiToken,
  type ApiTokenEntry,
} from "./api-tokens-client";

const mockFetch = fetchWithAuth as unknown as ReturnType<typeof vi.fn>;

function response(
  body: unknown,
  init?: { ok?: boolean; status?: number }
): Response {
  return {
    ok: init?.ok ?? true,
    status: init?.status ?? 200,
    json: async () => body,
  } as unknown as Response;
}

const ENTRY: ApiTokenEntry = {
  token_id: "t-1",
  label: "laptop",
  hint: "iapi_v1_0123ab******k3Fq",
  scopes: ["sql:read"],
  created_at: "2026-11-12T10:00:00Z",
  expires_at: "2027-11-12T10:00:00Z",
};

beforeEach(() => {
  mockFetch.mockReset();
});

describe("listApiTokens", () => {
  it.each([
    [undefined, "/api/authenticator/v1/api-tokens"],
    ["c/1+", "/api/authenticator/v1/api-tokens?cursor=c%2F1%2B"],
  ])("asks for the page after %j at %s", async (cursor, url) => {
    const page = {
      items: [ENTRY],
      page_info: { next_cursor: null, prev_cursor: null, limit: 25 },
    };
    mockFetch.mockResolvedValueOnce(response(page));

    await expect(listApiTokens(cursor)).resolves.toEqual(page);
    expect(mockFetch).toHaveBeenCalledWith(url, { signal: undefined });
  });

  it("raises a refusal with its status", async () => {
    mockFetch.mockResolvedValueOnce(
      response(
        { context: { reason: "admin_role_required" } },
        { ok: false, status: 403 }
      )
    );

    await expect(listApiTokens(undefined)).rejects.toMatchObject({
      status: 403,
    });
  });
});

describe("createApiToken", () => {
  it("posts the label and lifetime and hands back the token once", async () => {
    const created = {
      token_id: "t-2",
      token: "iapi_synthetic-token-for-tests",
      label: "ci",
      hint: "iapi_v1_0123ac******ests",
      scopes: ["v3:api"],
      created_at: "2026-11-12T10:00:00Z",
      expires_at: "2026-12-12T10:00:00Z",
    };
    mockFetch.mockResolvedValueOnce(response(created, { status: 201 }));

    await expect(
      createApiToken({ label: "ci", lifetime_days: 30, scopes: ["v3:api"] })
    ).resolves.toEqual(created);
    expect(mockFetch).toHaveBeenCalledWith("/api/authenticator/v1/api-tokens", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        label: "ci",
        lifetime_days: 30,
        scopes: ["v3:api"],
      }),
    });
  });
});

describe("revokeApiToken", () => {
  it("posts the reason to the token's revoke action", async () => {
    mockFetch.mockResolvedValueOnce(response(null, { status: 204 }));

    await expect(revokeApiToken("t-1", "superseded")).resolves.toBeUndefined();
    expect(mockFetch).toHaveBeenCalledWith(
      "/api/authenticator/v1/api-tokens/t-1/revoke",
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ reason: "superseded" }),
      }
    );
  });
});
