import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/api/fetch-with-auth", () => ({ fetchWithAuth: vi.fn() }));

import { fetchWithAuth } from "@/api/fetch-with-auth";

import {
  bindAccounts,
  detachAccount,
  getAccountBinding,
  getAttention,
  getMe,
  getPerson,
  getPersonAccounts,
  IdentityApiError,
  grantPersonRole,
  listPeople,
  listPersonRoles,
  listRoleHolders,
  listSources,
  mergePersons,
  revokePersonRole,
  ROLE_HOLDERS_MAX,
  searchAccounts,
  searchPersons,
} from "./identity-client";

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

beforeEach(() => {
  mockFetch.mockReset();
});

describe("listPeople", () => {
  it("GETs one caller-visible roster page from /people", async () => {
    mockFetch.mockResolvedValueOnce(
      response({
        items: [
          {
            person_id: "019e27bc-dec0-7626-81a9-c5524662a6a9",
            display_name: null,
            first_name: null,
            last_name: null,
            username: "example-user",
            email: null,
            attributes: { department: "Engineering" },
            manager_person_id: null,
            manager_name: null,
          },
        ],
        next_cursor: "next-page",
      })
    );

    const page = await listPeople({ cursor: "current-page", limit: 250 });

    expect(mockFetch).toHaveBeenCalledWith(
      "/api/identity/v1/people?cursor=current-page&limit=250"
    );
    expect(page.items[0]).toMatchObject({
      person_id: "019e27bc-dec0-7626-81a9-c5524662a6a9",
      username: "example-user",
      attributes: { department: "Engineering" },
    });
    expect(page.next_cursor).toBe("next-page");
  });

  it("requests a searchable tenant roster for an admin console", async () => {
    mockFetch.mockResolvedValueOnce(response({ items: [] }));
    const controller = new AbortController();

    await listPeople(
      { q: "ada example", visibility: "tenant", limit: 50 },
      controller.signal
    );

    expect(mockFetch).toHaveBeenCalledWith(
      "/api/identity/v1/people?visibility=tenant&q=ada+example&limit=50",
      { signal: controller.signal }
    );
  });

  it("rejects a malformed roster response", async () => {
    mockFetch.mockResolvedValueOnce(response({ items: null }));

    await expect(listPeople()).rejects.toMatchObject({
      body: { error: "malformed_roster" },
    });
  });

  it("rejects a roster row whose manager name is not text", async () => {
    mockFetch.mockResolvedValueOnce(
      response({
        items: [
          {
            person_id: "019e27bc-dec0-7626-81a9-c5524662a6a9",
            display_name: null,
            first_name: null,
            last_name: null,
            username: "example-user",
            email: null,
            attributes: {},
            manager_person_id: null,
            manager_name: 42,
          },
        ],
        next_cursor: null,
      })
    );

    await expect(listPeople()).rejects.toMatchObject({
      body: { error: "malformed_roster" },
    });
  });
});

describe("getPerson", () => {
  it("GETs canonical person detail and maps roster attributes", async () => {
    mockFetch.mockResolvedValueOnce(
      response({
        person_id: "019e27bc-dec0-7626-81a9-c5524662a6a9",
        email: "bob.park@example.com",
        display_name: "Bob Park",
        first_name: "Bob",
        last_name: "Park",
        username: "bpark",
        attributes: {
          department: "Engineering",
          job_title: "Lead",
        },
        manager_person_id: "019e27bc-dec0-7626-81a9-c5524662a6aa",
        manager_name: null,
      })
    );

    const person = await getPerson("019e27bc-dec0-7626-81a9-c5524662a6a9");

    expect(mockFetch).toHaveBeenCalledWith(
      "/api/identity/v1/people/019e27bc-dec0-7626-81a9-c5524662a6a9"
    );
    expect(person.person_id).toBe("019e27bc-dec0-7626-81a9-c5524662a6a9");
    expect(person.email).toBe("bob.park@example.com");
    expect(person.first_name).toBe("Bob");
    expect(person.job_title).toBe("Lead");
    expect(person.department).toBe("Engineering");
    expect(person.parent_person_id).toBe(
      "019e27bc-dec0-7626-81a9-c5524662a6aa"
    );
    expect(person.subordinates).toEqual([]);
  });

  it("throws IdentityApiError with the status + body on a non-ok response", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ error: "not_found" }, { ok: false, status: 404 })
    );

    await expect(
      getPerson("019e27bc-dec0-7626-81a9-c5524662a6a9")
    ).rejects.toMatchObject({
      name: "IdentityApiError",
      status: 404,
      body: { error: "not_found" },
    });
  });

  it("throws IdentityApiError(invalid_json) when the body is not JSON", async () => {
    mockFetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => {
        throw new SyntaxError("Unexpected token");
      },
    } as unknown as Response);

    await expect(
      getPerson("019e27bc-dec0-7626-81a9-c5524662a6a9")
    ).rejects.toMatchObject({
      status: 200,
      body: { error: "invalid_json" },
    });
  });

  it("rejects person detail missing the required person id", async () => {
    mockFetch.mockResolvedValueOnce(response({ attributes: {} } as never));

    const err = await getPerson("019e27bc-dec0-7626-81a9-c5524662a6a9").catch(
      (e: unknown) => e
    );
    expect(err).toBeInstanceOf(IdentityApiError);
    expect((err as IdentityApiError).body).toEqual({
      error: "malformed_person",
    });
  });
});

describe("getMe", () => {
  it("GETs /me and returns the caller with their roles verbatim", async () => {
    mockFetch.mockResolvedValueOnce(
      response({
        person_id: "019e27bc-dec0-7626-81a9-c5524662a6a9",
        insight_tenant_id: "t-1",
        roles: [
          { role_id: "a4d11000-0000-4000-8000-000000000001", name: "admin" },
        ],
      })
    );

    const me = await getMe();

    expect(mockFetch.mock.calls[0][0]).toBe("/api/identity/v1/me");
    expect(me.roles).toEqual([
      { role_id: "a4d11000-0000-4000-8000-000000000001", name: "admin" },
    ]);
  });

  it("keeps an empty roles list as a valid 'not an admin' answer", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ person_id: "p-1", insight_tenant_id: "t-1", roles: [] })
    );

    await expect(getMe()).resolves.toMatchObject({ roles: [] });
  });

  it("throws on an HTTP failure instead of pretending to an empty grant", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ title: "unauthenticated" }, { ok: false, status: 401 })
    );

    await expect(getMe()).rejects.toMatchObject({ status: 401 });
  });

  it("rejects a malformed body rather than reading it as 'no roles'", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ person_id: "p-1", insight_tenant_id: "t-1" } as never)
    );

    await expect(getMe()).rejects.toMatchObject({
      body: { error: "malformed_me" },
    });
  });

  it.each([
    ["a null member", [null]],
    ["a non-object member", ["admin"]],
    ["a member with no role_id", [{ name: "admin" }]],
    ["a member whose role_id is blank", [{ role_id: "  ", name: "admin" }]],
  ])("rejects a roles array with %s", async (_name, roles) => {
    mockFetch.mockResolvedValueOnce(
      response({ person_id: "p-1", insight_tenant_id: "t-1", roles } as never)
    );

    await expect(getMe()).rejects.toMatchObject({
      body: { error: "malformed_me" },
    });
  });
});

describe("getAttention", () => {
  it("GETs the review queue with its limit and returns items + rates", async () => {
    mockFetch.mockResolvedValueOnce(
      response({
        items: [
          {
            kind: "contested",
            source: "github",
            source_id: "01900000-0000-7000-8000-00000000aa01",
            account_id: "dev-42",
            email: "dev42@example.com",
            username: null,
            candidates: [],
          },
        ],
        rates: {
          persons: 1,
          observed: 1,
          bound: 0,
          pending: 1,
          no_evidence: 0,
          excluded: 0,
        },
      })
    );

    const queue = await getAttention(50);

    expect(mockFetch.mock.calls[0][0]).toBe(
      "/api/identity/v1/resolution/attention?limit=50"
    );
    expect(queue.items).toHaveLength(1);
    expect(queue.rates.pending).toBe(1);
  });

  it("rejects a malformed body rather than reading it as an empty queue", async () => {
    mockFetch.mockResolvedValueOnce(response({ rates: null } as never));

    await expect(getAttention()).rejects.toMatchObject({
      body: { error: "malformed_attention" },
    });
  });

  it("throws on an HTTP failure (a revoked role must not look like zero work)", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ title: "forbidden" }, { ok: false, status: 403 })
    );

    await expect(getAttention()).rejects.toMatchObject({ status: 403 });
  });
});

describe("source filter on the wire", () => {
  const empty = { items: [], rates: { observed: 0, bound: 0, pending: 0, no_evidence: 0, excluded: 0 } };

  it("leaves the source param off when no sources are picked", async () => {
    mockFetch.mockResolvedValueOnce(response(empty));
    await getAttention(50, []);
    expect(mockFetch.mock.calls[0][0]).toBe("/api/identity/v1/resolution/attention?limit=50");
  });

  it("sends picked sources comma-joined and sorted on the queue", async () => {
    mockFetch.mockResolvedValueOnce(response(empty));
    await getAttention(50, ["gitlab", "github"]);
    expect(mockFetch.mock.calls[0][0]).toBe(
      "/api/identity/v1/resolution/attention?limit=50&source=github,gitlab"
    );
  });

  it("trims and drops blank entries before sending", async () => {
    mockFetch.mockResolvedValueOnce(response(empty));
    await getAttention(50, [" gitlab ", "", "github", "gitlab"]);
    expect(mockFetch.mock.calls[0][0]).toBe(
      "/api/identity/v1/resolution/attention?limit=50&source=github,gitlab"
    );
  });

  it("sends picked kinds comma-joined and sorted after the sources", async () => {
    mockFetch.mockResolvedValueOnce(response(empty));
    await getAttention(50, ["gitlab"], ["no_evidence", "contested", "no_evidence"]);
    expect(mockFetch.mock.calls[0][0]).toBe(
      "/api/identity/v1/resolution/attention?limit=50&source=gitlab&kind=contested,no_evidence"
    );
  });

  it("leaves the kind param off when no kinds are asked for", async () => {
    mockFetch.mockResolvedValueOnce(response(empty));
    await getAttention(50, [], []);
    expect(mockFetch.mock.calls[0][0]).toBe("/api/identity/v1/resolution/attention?limit=50");
  });

  it("omits source from the account search when none are picked", async () => {
    mockFetch.mockResolvedValueOnce(response({ items: [] }));
    await searchAccounts("ann", {}, undefined, []);
    expect(mockFetch.mock.calls[0][0]).toBe("/api/identity/v1/resolution/accounts?q=ann");
  });

  it("sends picked sources on the account search beside the query", async () => {
    mockFetch.mockResolvedValueOnce(response({ items: [] }));
    await searchAccounts("ann", { limit: 50 }, undefined, ["gitlab", "github"]);
    expect(mockFetch.mock.calls[0][0]).toBe(
      "/api/identity/v1/resolution/accounts?q=ann&limit=50&source=github,gitlab"
    );
  });

  it("lists the sources from /resolution/sources", async () => {
    mockFetch.mockResolvedValueOnce(response({ items: ["github", "gitlab"] }));
    await expect(listSources()).resolves.toEqual(["github", "gitlab"]);
    expect(mockFetch.mock.calls[0][0]).toBe("/api/identity/v1/resolution/sources");
  });

  it("throws on a failed sources read", async () => {
    mockFetch.mockResolvedValueOnce(response({}, { ok: false, status: 403 }));
    await expect(listSources()).rejects.toMatchObject({ status: 403 });
  });
});

describe("getAccountBinding", () => {
  it("URI-encodes every path segment — an account_id with slashes cannot escape", async () => {
    mockFetch.mockResolvedValueOnce(
      response({
        source: "github",
        source_id: "s",
        account_id: "a/b c",
        history: [],
      })
    );

    await getAccountBinding({
      source: "github",
      source_id: "s",
      account_id: "a/b c",
    });

    expect(mockFetch.mock.calls[0][0]).toBe(
      "/api/identity/v1/resolution/accounts/github/s/a%2Fb%20c"
    );
  });

  it("rejects a body without a history array", async () => {
    mockFetch.mockResolvedValueOnce(response({ source: "github" } as never));

    await expect(
      getAccountBinding({ source: "github", source_id: "s", account_id: "a" })
    ).rejects.toMatchObject({ body: { error: "malformed_binding" } });
  });
});

describe("correction verbs", () => {
  const ACCOUNT = {
    source: "github",
    source_id: "01900000-0000-7000-8000-00000000aa01",
    id: "dev-42",
  };
  const OK = {
    applied: 1,
    already_decided: 0,
    items: [{ ...ACCOUNT, account_id: "dev-42", outcome: "applied" }],
  };

  it("bind sends every binding in one call", async () => {
    mockFetch.mockResolvedValueOnce(response(OK));

    await bindAccounts({ bindings: [{ account: ACCOUNT, person_id: "p-1" }] });

    const [url, init] = mockFetch.mock.calls[0];
    expect(url).toBe("/api/identity/v1/resolution/bind");
    expect(JSON.parse((init as RequestInit).body as string)).toEqual({
      bindings: [{ account: ACCOUNT, person_id: "p-1" }],
      comment: "",
    });
  });

  it("merge names source and target explicitly", async () => {
    mockFetch.mockResolvedValueOnce(response(OK));

    await mergePersons({ source_person_id: "p-1", target_person_id: "p-2" });

    const [url, init] = mockFetch.mock.calls[0];
    expect(url).toBe("/api/identity/v1/resolution/merge");
    expect(JSON.parse((init as RequestInit).body as string)).toMatchObject({
      source_person_id: "p-1",
      target_person_id: "p-2",
    });
  });

  it("detach returns the freshly minted person", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ ...OK, new_person_id: "p-new" })
    );

    const outcome = await detachAccount({ account: ACCOUNT });

    expect(outcome.new_person_id).toBe("p-new");
  });

  it("a refusal body without items is malformed, not silently empty", async () => {
    mockFetch.mockResolvedValueOnce(response({ applied: 0 } as never));

    await expect(
      bindAccounts({ bindings: [{ account: ACCOUNT, person_id: "p-1" }] })
    ).rejects.toMatchObject({
      body: { error: "malformed_correction" },
    });
  });
});

describe("searchPersons", () => {
  it("URI-encodes the terms", async () => {
    mockFetch.mockResolvedValueOnce(response({ items: [], truncated: false }));

    await searchPersons("iva example.com");

    expect(mockFetch.mock.calls[0][0]).toBe(
      "/api/identity/v1/persons?q=iva%20example.com"
    );
  });

  it("rejects a malformed body rather than reading it as no matches", async () => {
    mockFetch.mockResolvedValueOnce(response({ truncated: false } as never));

    await expect(searchPersons("x y")).rejects.toMatchObject({
      body: { error: "malformed_search" },
    });
  });

  it("hands the caller's abort signal to the request", async () => {
    mockFetch.mockResolvedValueOnce(response({ items: [] }));
    const controller = new AbortController();

    await searchPersons("iva", { limit: 50 }, controller.signal);

    expect(mockFetch.mock.calls[0][1]).toMatchObject({
      signal: controller.signal,
    });
  });
});

describe("getPersonAccounts", () => {
  const OWNED = {
    person_id: "01900000-0000-7000-8000-0000000000b0",
    accounts: [
      {
        source: "github",
        source_id: "01900000-0000-7000-8000-00000000aa01",
        account_id: "gh-1",
        email: "gh-1@example.com",
        username: null,
        bound_by_operator: true,
      },
    ],
  };

  it("URI-encodes the person id and returns the accounts", async () => {
    mockFetch.mockResolvedValueOnce(response(OWNED));

    await expect(getPersonAccounts(OWNED.person_id)).resolves.toEqual(OWNED);
    expect(mockFetch.mock.calls[0][0]).toBe(
      `/api/identity/v1/resolution/persons/${OWNED.person_id}/accounts`
    );
  });

  it("keeps an empty account list a valid answer", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ person_id: "p-1", accounts: [] })
    );

    await expect(getPersonAccounts("p-1")).resolves.toMatchObject({
      accounts: [],
    });
  });

  it("throws on an HTTP failure instead of reporting nothing to move", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ title: "forbidden" }, { ok: false, status: 403 })
    );

    await expect(getPersonAccounts("p-1")).rejects.toMatchObject({
      status: 403,
    });
  });

  it("rejects a malformed body rather than reading it as nothing to move", async () => {
    mockFetch.mockResolvedValueOnce(response({ person_id: "p-1" } as never));

    await expect(getPersonAccounts("p-1")).rejects.toMatchObject({
      body: { error: "malformed_accounts" },
    });
  });
});

describe("listPersonRoles", () => {
  it("GETs a person's active assignments from /person-roles", async () => {
    mockFetch.mockResolvedValueOnce(
      response({
        items: [
          {
            person_role_id: "019e27bc-0000-7000-8000-000000000001",
            insight_tenant_id: "3f1d8f4e-6c2a-4a9b-91d7-8e5c0b2a7f36",
            person_id: "019e27bc-dec0-7626-81a9-c5524662a6a9",
            role_id: "a4d11000-0000-4000-8000-000000000001",
            valid_from: "2026-09-14T10:28:18Z",
            valid_to: null,
            author_person_id: "019e27bc-dec0-7626-81a9-c5524662a6aa",
            reason: null,
            created_at: "2026-09-14T10:28:18Z",
          },
        ],
        next_cursor: null,
      })
    );

    const held = await listPersonRoles("019e27bc-dec0-7626-81a9-c5524662a6a9");

    expect(mockFetch).toHaveBeenCalledWith(
      "/api/identity/v1/person-roles?person=019e27bc-dec0-7626-81a9-c5524662a6a9&active=true",
      undefined
    );
    expect(held).toHaveLength(1);
    expect(held[0].role_id).toBe("a4d11000-0000-4000-8000-000000000001");
  });

  it("rejects an answer whose items are not a list", async () => {
    mockFetch.mockResolvedValueOnce(response({ items: null }));

    await expect(listPersonRoles("p-1")).rejects.toMatchObject({
      body: { error: "malformed_person_roles" },
    });
  });

  it("raises the status when the read is refused", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ error: "forbidden" }, { ok: false, status: 403 })
    );

    await expect(listPersonRoles("p-1")).rejects.toMatchObject({ status: 403 });
  });
});

describe("listRoleHolders", () => {
  const ADMIN = "a4d11000-0000-4000-8000-000000000001";

  function assignments(count: number) {
    return Array.from({ length: count }, (_, index) => ({
      person_role_id: `role-${index}`,
      person_id: `019E27BC-0000-7000-8000-${String(index).padStart(12, "0")}`,
      role_id: ADMIN,
    }));
  }

  it("names every holder, normalized, when the listing ends inside its page", async () => {
    const rows = assignments(ROLE_HOLDERS_MAX - 1);
    mockFetch.mockResolvedValueOnce(response({ items: rows }));

    await expect(listRoleHolders(ADMIN)).resolves.toEqual({
      complete: true,
      personIds: new Set(rows.map((row) => row.person_id.toLowerCase())),
    });
  });

  it("reports a listing that filled its one page as partial", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ items: assignments(ROLE_HOLDERS_MAX) })
    );

    await expect(listRoleHolders(ADMIN)).resolves.toEqual({ complete: false });
  });
});

describe("grantPersonRole", () => {
  it("POSTs the person and role to /person-roles", async () => {
    mockFetch.mockResolvedValueOnce(
      response(
        {
          person_role_id: "019e27bc-0000-7000-8000-000000000002",
          person_id: "p-1",
          role_id: "a4d11000-0000-4000-8000-000000000001",
          valid_to: null,
        },
        { status: 201 }
      )
    );

    const granted = await grantPersonRole({
      person_id: "p-1",
      role_id: "a4d11000-0000-4000-8000-000000000001",
      reason: "authoring",
    });

    expect(mockFetch).toHaveBeenCalledWith("/api/identity/v1/person-roles", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        person_id: "p-1",
        role_id: "a4d11000-0000-4000-8000-000000000001",
        reason: "authoring",
      }),
    });
    expect(granted.person_role_id).toBe("019e27bc-0000-7000-8000-000000000002");
  });

  it("raises the status when the grant is refused", async () => {
    mockFetch.mockResolvedValueOnce(
      response({ error: "forbidden" }, { ok: false, status: 403 })
    );

    await expect(
      grantPersonRole({ person_id: "p-1", role_id: "r-1" })
    ).rejects.toMatchObject({ status: 403 });
  });
});

describe("revokePersonRole", () => {
  it("DELETEs the assignment by its own id", async () => {
    mockFetch.mockResolvedValueOnce(
      response(null, { status: 204 })
    );

    await revokePersonRole("019e27bc-0000-7000-8000-000000000001");

    expect(mockFetch).toHaveBeenCalledWith(
      "/api/identity/v1/person-roles/019e27bc-0000-7000-8000-000000000001",
      { method: "DELETE" }
    );
  });

  it("carries the last-admin refusal through as the error body", async () => {
    mockFetch.mockResolvedValueOnce(
      response(
        { context: { reason: "last_admin_protected" } },
        { ok: false, status: 409 }
      )
    );

    await expect(revokePersonRole("pr-1")).rejects.toMatchObject({
      status: 409,
      body: { context: { reason: "last_admin_protected" } },
    });
  });
});
