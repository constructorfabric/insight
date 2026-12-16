import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { authStore } from "./auth-store";
import { loadSession, tenantNav } from "./session";

const fetchMock = () => globalThis.fetch as ReturnType<typeof vi.fn>;

describe("loadSession", () => {
  beforeEach(() => {
    authStore.reset();
    vi.stubGlobal("fetch", vi.fn());
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    authStore.reset();
  });

  it("populates the store from a 200 /auth/me and returns that session", async () => {
    fetchMock().mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        user: "p-1",
        email: "bob@example.com",
        tenant_id: "t-1",
        roles: ["user"],
        csrf_token: "csrf-1",
        expires_at: 1770000600,
        refresh_at: 1770000510,
      }),
    });

    const session = await loadSession();

    const snap = authStore.getSnapshot();
    expect(snap.status).toBe("authenticated");
    expect(session).toBe(snap.session);
    expect(snap.session).toEqual({
      personId: "p-1",
      email: "bob@example.com",
      tenantId: "t-1",
      roles: ["user"],
      csrfToken: "csrf-1",
      expiresAt: 1770000600,
      refreshAt: 1770000510,
      impersonatorEmail: null,
    });
    const [url, init] = fetchMock().mock.calls[0];
    expect(url).toBe("/auth/me");
    expect(init).toMatchObject({ credentials: "include" });
  });

  it("defaults missing fields to empty values (csrf_token present)", async () => {
    fetchMock().mockResolvedValueOnce({
      ok: true,
      json: async () => ({ csrf_token: "csrf-1" }),
    });

    await loadSession();

    expect(authStore.getSnapshot().session).toEqual({
      personId: "",
      email: "",
      tenantId: "",
      roles: [],
      csrfToken: "csrf-1",
      expiresAt: null,
      refreshAt: null,
      impersonatorEmail: null,
    });
  });

  it("surfaces impersonator_email from a view-as session (insight#1941)", async () => {
    fetchMock().mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        user: "p-target",
        email: "target@example.com",
        csrf_token: "csrf-1",
        impersonator_email: "admin@example.com",
      }),
    });

    await loadSession();

    expect(authStore.getSnapshot().session).toMatchObject({
      email: "target@example.com",
      impersonatorEmail: "admin@example.com",
    });
  });

  it("stores malformed timing fields as absent (driver never schedules from them)", async () => {
    fetchMock().mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        csrf_token: "csrf-1",
        expires_at: "1770000600",
        refresh_at: Number.NaN,
      }),
    });

    await loadSession();

    expect(authStore.getSnapshot().session).toMatchObject({
      expiresAt: null,
      refreshAt: null,
    });
  });

  it("fails closed to unauthenticated when /auth/me omits csrf_token", async () => {
    fetchMock().mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        user: "p-1",
        email: "bob@example.com",
        tenant_id: "t-1",
        roles: ["user"],
      }),
    });

    const session = await loadSession();

    expect(session).toBeNull();
    expect(authStore.getSnapshot().status).toBe("unauthenticated");
  });

  it("fails closed to unauthenticated on a non-ok response", async () => {
    fetchMock().mockResolvedValueOnce({ ok: false, json: async () => ({}) });

    const session = await loadSession();

    expect(session).toBeNull();
    expect(authStore.getSnapshot().status).toBe("unauthenticated");
  });

  it("fails closed on a network error reaching the authenticator", async () => {
    fetchMock().mockRejectedValueOnce(new Error("network down"));

    const session = await loadSession();

    expect(session).toBeNull();
    expect(authStore.getSnapshot().status).toBe("unauthenticated");
  });

  it.each([
    [
      "tenant A",
      { tenant_id: "t-a", tenant_display_name: "Example A", tenant_settings: { frontend: { nav: { hide: ["zone:reports"] } } } },
      { tenantId: "t-a", tenantDisplayName: "Example A", tenantNav: { hide: ["zone:reports"] } },
    ],
    [
      "tenant B",
      { tenant_id: "t-b", tenant_display_name: "Example B", tenant_settings: { frontend: { nav: { hide: [], planned: ["zone:aicost"] } } } },
      { tenantId: "t-b", tenantDisplayName: "Example B", tenantNav: { hide: [], planned: ["zone:aicost"] } },
    ],
  ])("keeps the title and nav of %s only", async (_case, me, expected) => {
    fetchMock().mockResolvedValueOnce({
      ok: true,
      json: async () => ({ csrf_token: "csrf-1", ...me }),
    });

    const session = await loadSession();

    expect(session).toMatchObject(expected);
    expect(Object.keys(session?.tenantNav ?? {}).sort()).toEqual(
      Object.keys(expected.tenantNav).sort()
    );
  });

  it("leaves title and nav unset when /auth/me has no tenant fields", async () => {
    fetchMock().mockResolvedValueOnce({
      ok: true,
      json: async () => ({ csrf_token: "csrf-1", tenant_display_name: "  " }),
    });

    const session = await loadSession();

    expect(session?.tenantDisplayName).toBeUndefined();
    expect(session?.tenantNav).toBeUndefined();
  });
});

describe("tenantNav", () => {
  it.each([
    ["no settings", undefined],
    ["no frontend group", {}],
    ["a nav that is not an object", { frontend: { nav: "zone:reports" } }],
    ["lists that are not lists", { frontend: { nav: { hide: "zone:reports" } } }],
  ])("is unset for %s", (_case, settings) => {
    expect(tenantNav(settings)).toBeUndefined();
  });

  it("drops entries that are not strings", () => {
    expect(tenantNav({ frontend: { nav: { hide: ["zone:reports", 1] } } })).toEqual({
      hide: ["zone:reports"],
    });
  });
});
