import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import * as identityClient from "@/api/identity-client";

vi.mock("@/api/identity-client");

const session = vi.hoisted(() => ({ value: { scope: "tenant-a" } as unknown }));
vi.mock("@/auth/use-auth", () => ({
  useAuth: () => ({ session: session.value }),
}));
vi.mock("@/auth/session-scope", () => ({
  sessionAuthorizationScope: (s: unknown) =>
    s == null ? null : (s as { scope: string }).scope,
}));

import {
  listsAnyAccount,
  useAttention,
  listsAnyone,
  useAccountList,
  useAccountSources,
  useBindAccounts,
  useDetachAccount,
  useExcludeAccount,
  useMergePersons,
  usePersonList,
  useReadAccountBinding,
} from "./identity-resolution";

const searchPersons = vi.mocked(identityClient.searchPersons);
const listPeople = vi.mocked(identityClient.listPeople);

const bindAccounts = vi.mocked(identityClient.bindAccounts);

const ATTENTION_KEY = [
  "identity",
  "resolution",
  "attention",
  "tenant-a",
  identityClient.QUEUE_FIRST_PAGE,
  [],
  [],
];

const REF = {
  source: "github",
  source_id: "01900000-0000-7000-8000-00000000aa01",
  account_id: "a1",
};

function item(account_id: string): identityClient.AttentionItem {
  return {
    kind: "contested",
    source: REF.source,
    source_id: REF.source_id,
    account_id,
    email: `${account_id}@example.com`,
    username: null,
    candidates: [],
  };
}

function outcome(status: string): identityClient.CorrectionResponse {
  return {
    applied: status === "applied" ? 1 : 0,
    already_decided: 0,
    items: [{ ...REF, outcome: status }],
  };
}

function harness() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const wrapper = ({ children }: { children: ReactNode }) =>
    createElement(QueryClientProvider, { client: queryClient }, children);
  return { queryClient, wrapper };
}

beforeEach(() => {
  vi.resetAllMocks();
  session.value = { scope: "tenant-a" };
});

describe("useReadAccountBinding", () => {
  const getAccountBinding = vi.mocked(identityClient.getAccountBinding);

  it("asks the server each time, even when the binding of the account is cached", async () => {
    const { wrapper } = harness();
    getAccountBinding
      .mockResolvedValueOnce({ ...REF, person_id: null, history: [] })
      .mockResolvedValueOnce({ ...REF, person_id: "01900000-0000-7000-8000-0000000000b2", history: [] });
    const { result } = renderHook(() => useReadAccountBinding(), { wrapper });

    await result.current(REF);
    const live = await result.current(REF);

    expect(live.person_id).toBe("01900000-0000-7000-8000-0000000000b2");
    expect(getAccountBinding).toHaveBeenCalledTimes(2);
  });
});

describe("useBindAccounts cache behavior", () => {
  it("drops the decided row from the cached queue under the real key", async () => {
    const { queryClient, wrapper } = harness();
    queryClient.setQueryData(ATTENTION_KEY, {
      items: [item("a1"), item("a2")],
      rates: { persons: 2, observed: 2, bound: 0, pending: 2, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    bindAccounts.mockResolvedValueOnce(outcome("applied"));

    const { result } = renderHook(() => useBindAccounts(), { wrapper });
    result.current.mutate({
      bindings: [
        {
          account: { source: REF.source, source_id: REF.source_id, id: REF.account_id },
          person_id: "01900000-0000-7000-8000-0000000000b0",
        },
      ],
    });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    const cached = queryClient.getQueryData<identityClient.AttentionResponse>(
      ATTENTION_KEY,
    );
    expect(cached?.items.map((i) => i.account_id)).toEqual(["a2"]);
  });

  it("keeps a refused row in the cached queue", async () => {
    const { queryClient, wrapper } = harness();
    queryClient.setQueryData(ATTENTION_KEY, {
      items: [item("a1")],
      rates: { persons: 1, observed: 1, bound: 0, pending: 1, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    bindAccounts.mockResolvedValueOnce(outcome("refused"));

    const { result } = renderHook(() => useBindAccounts(), { wrapper });
    result.current.mutate({
      bindings: [
        {
          account: { source: REF.source, source_id: REF.source_id, id: REF.account_id },
          person_id: "01900000-0000-7000-8000-0000000000b0",
        },
      ],
    });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    const cached = queryClient.getQueryData<identityClient.AttentionResponse>(
      ATTENTION_KEY,
    );
    expect(cached?.items).toHaveLength(1);
  });

  it("invalidates the resolution reads and the person-search cache", async () => {
    const { queryClient, wrapper } = harness();
    const invalidate = vi.spyOn(queryClient, "invalidateQueries");
    bindAccounts.mockResolvedValueOnce(outcome("applied"));

    const { result } = renderHook(() => useBindAccounts(), { wrapper });
    result.current.mutate({
      bindings: [
        {
          account: { source: REF.source, source_id: REF.source_id, id: REF.account_id },
          person_id: "01900000-0000-7000-8000-0000000000b0",
        },
      ],
    });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    const keys = invalidate.mock.calls.map((c) => c[0]?.queryKey);
    expect(keys).toContainEqual(["identity", "resolution"]);
    expect(keys).toContainEqual(["identity", "persons", "search"]);
    expect(keys).toContainEqual(["identity", "people", "search"]);
  });
});

describe("the loaded account search after a decision", () => {
  const SEARCH_KEY = ["identity", "resolution", "account-search", "tenant-a", "browse", "", []];
  const WIRE = { source: REF.source, source_id: REF.source_id, id: REF.account_id };
  const BOB = { person_id: "01900000-0000-7000-8000-0000000000b0", display_name: "Bob Park" };
  const CAROL = { person_id: "01900000-0000-7000-8000-0000000000c0", display_name: "Carol Chen" };
  const NEW_ID = "01900000-0000-7000-8000-0000000000f0";
  const excludeAccount = vi.mocked(identityClient.excludeAccount);
  const detachAccount = vi.mocked(identityClient.detachAccount);
  const mergePersons = vi.mocked(identityClient.mergePersons);

  function found(account_id: string, over: Partial<identityClient.AccountMatch> = {}) {
    return { ...REF, account_id, person: null, bound_by_operator: false, ...over };
  }

  function loaded(queryClient: QueryClient, first: identityClient.AccountMatch) {
    queryClient.setQueryData(SEARCH_KEY, {
      pages: [{ items: [first], next_cursor: "next" }, { items: [found("a2")] }],
      pageParams: [undefined, "next"],
    });
  }

  function shown(queryClient: QueryClient) {
    const cached = queryClient.getQueryData<{ pages: identityClient.AccountSearchResponse[] }>(SEARCH_KEY);
    return cached?.pages.flatMap((page) => page.items) ?? [];
  }

  it.each<[string, identityClient.AccountMatch, identityClient.PersonSummary[], string]>([
    ["the assigned person", found(REF.account_id, { address_holder: BOB }), [CAROL], "Carol Chen"],
    ["the person who has the account, when kept", found(REF.account_id, { person: BOB }), [], "Bob Park"],
  ])("shows %s on the decided account at once", async (_case, first, people, name) => {
    const { queryClient, wrapper } = harness();
    loaded(queryClient, first);
    bindAccounts.mockResolvedValueOnce(outcome("applied"));
    const target = people[0] ?? first.person;

    const { result } = renderHook(() => useBindAccounts(), { wrapper });
    result.current.mutate({ bindings: [{ account: WIRE, person_id: target?.person_id ?? "" }], people });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    const [decided, other] = shown(queryClient);
    expect(decided?.person?.display_name).toBe(name);
    expect(other).toEqual(found("a2"));
  });

  it("shows an account marked as not a person with no person at once", async () => {
    const { queryClient, wrapper } = harness();
    loaded(queryClient, found(REF.account_id, { person: BOB }));
    excludeAccount.mockResolvedValueOnce(outcome("applied"));

    const { result } = renderHook(() => useExcludeAccount(), { wrapper });
    result.current.mutate({ account: WIRE });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(shown(queryClient)[0]).toMatchObject({ person: null, excluded: true });
  });

  it("shows the new person on an account made a separate person at once", async () => {
    const { queryClient, wrapper } = harness();
    loaded(queryClient, found(REF.account_id, { person: BOB }));
    detachAccount.mockResolvedValueOnce({ ...outcome("applied"), new_person_id: NEW_ID });

    const { result } = renderHook(() => useDetachAccount(), { wrapper });
    result.current.mutate({ account: WIRE });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    const [decided, other] = shown(queryClient);
    expect(decided?.person).toEqual({ person_id: NEW_ID });
    expect(other).toEqual(found("a2"));
  });

  it("shows the kept person on every merged account at once, and leaves a refused one as it was", async () => {
    const { queryClient, wrapper } = harness();
    queryClient.setQueryData(SEARCH_KEY, {
      pages: [
        { items: [found(REF.account_id, { person: BOB })], next_cursor: "next" },
        { items: [found("a2", { person: BOB }), found("a3", { person: BOB })] },
      ],
      pageParams: [undefined, "next"],
    });
    mergePersons.mockResolvedValueOnce({
      applied: 2,
      already_decided: 0,
      items: [
        { ...REF, outcome: "applied" },
        { ...REF, account_id: "a2", outcome: "applied" },
        { ...REF, account_id: "a3", outcome: "refused" },
      ],
    });

    const { result } = renderHook(() => useMergePersons(), { wrapper });
    result.current.mutate({ source_person_id: BOB.person_id, target_person_id: CAROL.person_id });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(shown(queryClient).map((account) => account.person?.person_id)).toEqual([
      CAROL.person_id,
      CAROL.person_id,
      BOB.person_id,
    ]);
  });

  it("leaves the account as it was when the server refused to make a separate person", async () => {
    const { queryClient, wrapper } = harness();
    loaded(queryClient, found(REF.account_id, { person: BOB }));
    detachAccount.mockResolvedValueOnce(outcome("refused"));

    const { result } = renderHook(() => useDetachAccount(), { wrapper });
    result.current.mutate({ account: WIRE });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(shown(queryClient)[0]?.person).toEqual(BOB);
  });

  it("leaves a refused account as it was", async () => {
    const { queryClient, wrapper } = harness();
    loaded(queryClient, found(REF.account_id, { person: BOB }));
    bindAccounts.mockResolvedValueOnce(outcome("refused"));

    const { result } = renderHook(() => useBindAccounts(), { wrapper });
    result.current.mutate({ bindings: [{ account: WIRE, person_id: CAROL.person_id }], people: [CAROL] });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(shown(queryClient)[0]?.person).toEqual(BOB);
  });
});

describe("usePersonList", () => {
  const searchPersons = vi.mocked(identityClient.searchPersons);

  function roster(): identityClient.PersonSearchResponse {
    return { items: [{ person_id: "01900000-0000-7000-8000-0000000000b0" }] };
  }

  it("uses the tenant canonical roster for roster people", async () => {
    const { wrapper } = harness();
    listPeople.mockResolvedValue({
      items: [
        {
          person_id: "01900000-0000-7000-8000-0000000000b0",
          display_name: "Example Person",
          first_name: "Example",
          last_name: "Person",
          username: "example-person",
          email: "person@example.com",
          attributes: { job_title: "Engineer", status: "active" },
          manager_person_id: null,
          manager_name: null,
        },
      ],
    });

    const { result } = renderHook(
      () => usePersonList("example", "browse", "roster"),
      { wrapper },
    );

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(listPeople).toHaveBeenCalledWith(
      { q: "example", visibility: "tenant", limit: 50, cursor: undefined },
      expect.any(AbortSignal),
    );
    expect(searchPersons).not.toHaveBeenCalled();
    expect(result.current.data?.pages[0]?.items[0]).toMatchObject({
      display_name: "Example Person",
      job_title: "Engineer",
      status: "active",
    });
  });

  it.each([
    ["browse", true],
    ["match", false],
  ] as const)(
    "a blank query asks for the roster under %s intent: %s",
    async (intent, asks) => {
      const { wrapper } = harness();
      searchPersons.mockResolvedValue(roster());

      const { result } = renderHook(() => usePersonList("", intent), { wrapper });

      if (asks) {
        await waitFor(() => expect(result.current.isSuccess).toBe(true));
      }
      expect(searchPersons.mock.calls.length > 0).toBe(asks);
    },
  );

  it("does not serve the browsed roster to a match-intent caller", async () => {
    const { queryClient, wrapper } = harness();
    searchPersons.mockResolvedValue(roster());
    const browsed = renderHook(() => usePersonList("", "browse"), { wrapper });
    await waitFor(() => expect(browsed.result.current.isSuccess).toBe(true));

    const matching = renderHook(() => usePersonList("", "match"), { wrapper });

    expect(matching.result.current.data).toBeUndefined();
    expect(matching.result.current.hasNextPage).toBe(false);
    expect(
      queryClient.getQueryData(["identity", "persons", "search", "tenant-a", "browse", ""]),
    ).toBeDefined();
  });

  it("pages with the cursor the service returned", async () => {
    const { wrapper } = harness();
    searchPersons
      .mockResolvedValueOnce({ ...roster(), next_cursor: "c1" })
      .mockResolvedValueOnce(roster());

    const { result } = renderHook(() => usePersonList("iva", "match"), { wrapper });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(result.current.hasNextPage).toBe(true);
    await result.current.fetchNextPage();

    expect(searchPersons.mock.calls.map((c) => c[1]?.cursor)).toEqual([
      undefined,
      "c1",
    ]);
  });

  it.each([
    ["browse", "", true],
    ["browse", "   ", true],
    ["match", "", false],
    ["match", "   ", false],
    ["match", "iva", true],
    ["browse", "i", true],
    ["match", "i", true],
    ["match", " i ", true],
    ["match", "a b", true],
    ["match", "🙂", true],
  ] as const)(
    "listsAnyone(%s intent, %o) is %s",
    (intent, q, expected) => {
      expect(listsAnyone(q, intent)).toBe(expected);
    },
  );

  it.each([
    ["browse", "", true],
    ["browse", "   ", true],
    ["match", "", false],
    ["match", "   ", false],
    ["browse", "o", true],
    ["match", "o", true],
    ["browse", "oc", true],
    ["match", "oc", true],
    ["match", " oc ", true],
    ["match", "a b", true],
  ] as const)("listsAnyAccount(%s intent, %o) is %s", (intent, q, expected) => {
    expect(listsAnyAccount(q, intent)).toBe(expected);
  });
});

describe("useAccountList", () => {
  const searchAccounts = vi.mocked(identityClient.searchAccounts);

  function fold(): identityClient.AccountSearchResponse {
    return {
      items: [
        {
          source: "github",
          source_id: "01900000-0000-7000-8000-00000000aa01",
          account_id: "gh-1",
          email: "one@example.com",
          username: null,
          display_name: null,
          person: null,
          bound_by_operator: false,
        },
      ],
      next_cursor: null,
    };
  }

  it("does not serve the browsed fold to a match-intent caller", async () => {
    const { wrapper } = harness();
    searchAccounts.mockResolvedValue(fold());
    const browsed = renderHook(() => useAccountList("", "browse"), { wrapper });
    await waitFor(() => expect(browsed.result.current.isSuccess).toBe(true));

    const matching = renderHook(() => useAccountList("", "match"), { wrapper });

    expect(matching.result.current.data).toBeUndefined();
  });

  it.each([
    ["browse", true],
    ["match", false],
  ] as const)(
    "a blank field asks the service under %s intent: %s",
    async (intent, asks) => {
      const { wrapper } = harness();
      searchAccounts.mockResolvedValue(fold());

      const { result } = renderHook(() => useAccountList("", intent), { wrapper });

      if (asks) {
        await waitFor(() => expect(result.current.isSuccess).toBe(true));
      }
      expect(searchAccounts.mock.calls.length > 0).toBe(asks);
    },
  );
});

describe("source filter hooks", () => {
  const searchAccounts = vi.mocked(identityClient.searchAccounts);
  const getAttention = vi.mocked(identityClient.getAttention);
  const listSources = vi.mocked(identityClient.listSources);
  const empty = { items: [], next_cursor: null };

  it("asks the account list again when the sources change", async () => {
    const { wrapper } = harness();
    searchAccounts.mockResolvedValue(empty);

    const { result, rerender } = renderHook(
      ({ sources }) => useAccountList("", "browse", sources),
      { wrapper, initialProps: { sources: ["github"] } },
    );
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    rerender({ sources: ["github", "gitlab"] });
    await waitFor(() => expect(searchAccounts).toHaveBeenCalledTimes(2));

    expect(searchAccounts.mock.calls[1][3]).toEqual(["github", "gitlab"]);
  });

  it("keys the account list by the sorted source set", async () => {
    const { wrapper, queryClient: client } = harness();
    searchAccounts.mockResolvedValue(empty);

    const { result } = renderHook(
      () => useAccountList("", "browse", ["gitlab", "github"]),
      { wrapper },
    );
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    expect(
      client
        .getQueryCache()
        .findAll({ queryKey: ["identity", "resolution", "account-search"] })
        .map((q) => q.queryKey),
    ).toEqual([
      ["identity", "resolution", "account-search", "tenant-a", "browse", "", ["github", "gitlab"]],
    ]);
  });

  it("passes the sources to the attention read", async () => {
    const { wrapper } = harness();
    getAttention.mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });

    const { result } = renderHook(() => useAttention(50, ["gitlab", "github"]), { wrapper });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    expect(getAttention).toHaveBeenCalledWith(50, ["github", "gitlab"], []);
  });

  it("shows no rows of the previous source set while the new one is read", async () => {
    const { wrapper } = harness();
    const rates = { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 };
    getAttention.mockResolvedValueOnce({ items: [item("a1")], rates });

    const { result, rerender } = renderHook(
      ({ sources }) => useAttention(50, sources),
      { wrapper, initialProps: { sources: ["github"] } },
    );
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    getAttention.mockReturnValueOnce(new Promise(() => {}));
    rerender({ sources: ["gitlab"] });

    expect(result.current.data).toBeUndefined();
    expect(result.current.isPlaceholderData).toBe(false);
  });

  it("shows no accounts of the previous source set while the new one is read", async () => {
    const { wrapper } = harness();
    searchAccounts.mockResolvedValueOnce(empty);

    const { result, rerender } = renderHook(
      ({ sources }) => useAccountList("ann", "browse", sources),
      { wrapper, initialProps: { sources: ["github"] } },
    );
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    searchAccounts.mockReturnValueOnce(new Promise(() => {}));
    rerender({ sources: ["gitlab"] });

    expect(result.current.data).toBeUndefined();
  });

  it("keeps the accounts on screen while a new term is read for the same sources", async () => {
    const { wrapper } = harness();
    searchAccounts.mockResolvedValueOnce(empty);

    const { result, rerender } = renderHook(
      ({ q }) => useAccountList(q, "browse", ["github"]),
      { wrapper, initialProps: { q: "ann" } },
    );
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    searchAccounts.mockReturnValueOnce(new Promise(() => {}));
    rerender({ q: "anna" });

    expect(result.current.data).toBeDefined();
    expect(result.current.isPlaceholderData).toBe(true);
  });

  it("reads the source list", async () => {
    const { wrapper } = harness();
    listSources.mockResolvedValue(["github", "gitlab"]);

    const { result } = renderHook(() => useAccountSources(), { wrapper });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    expect(result.current.data).toEqual(["github", "gitlab"]);
  });
});

describe("usePersonList while a term is being typed", () => {
  function page(...names: string[]): identityClient.PersonSearchResponse {
    return {
      items: names.map((display_name, i) => ({
        person_id: `01900000-0000-7000-8000-0000000000${10 + i}`,
        display_name,
      })),
      next_cursor: null,
    };
  }

  it("keeps the rows it already has while the next term loads", async () => {
    const { wrapper } = harness();
    searchPersons.mockResolvedValueOnce(page("Ada Example"));
    const { result, rerender } = renderHook(({ q }) => usePersonList(q, "match"), {
      wrapper,
      initialProps: { q: "ada" },
    });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    let resolveNext: (value: identityClient.PersonSearchResponse) => void = () => {};
    searchPersons.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveNext = resolve;
      }),
    );
    rerender({ q: "adam" });

    expect(result.current.data?.pages[0]?.items[0]?.display_name).toBe("Ada Example");
    expect(result.current.isFetching).toBe(true);

    resolveNext(page("Adam Other"));
    await waitFor(() =>
      expect(result.current.data?.pages[0]?.items[0]?.display_name).toBe("Adam Other"),
    );
  });

  it("passes an abort signal the query can cancel with", async () => {
    const { wrapper } = harness();
    searchPersons.mockResolvedValueOnce(page("Ada Example"));

    const { result } = renderHook(() => usePersonList("ada", "match"), { wrapper });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    expect(searchPersons.mock.calls[0][2]).toBeInstanceOf(AbortSignal);
  });
});

describe("the prune across cached limits", () => {
  it("drops the decided row from every cached limit", async () => {
    const { queryClient, wrapper } = harness();
    const longer = ["identity", "resolution", "attention", "tenant-a", 400];
    for (const key of [ATTENTION_KEY, longer]) {
      queryClient.setQueryData(key, {
        items: [item("a1"), item("a2")],
        rates: { persons: 2, observed: 2, bound: 0, pending: 2, no_source_id: 0, no_evidence: 0, excluded: 0 },
      });
    }
    bindAccounts.mockResolvedValue(outcome("applied"));

    const { result } = renderHook(() => useBindAccounts(), { wrapper });
    result.current.mutate({
      bindings: [
        {
          account: { source: REF.source, source_id: REF.source_id, id: REF.account_id },
          person_id: "01900000-0000-7000-8000-0000000000b0",
        },
      ],
    });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    for (const key of [ATTENTION_KEY, longer]) {
      const cached = queryClient.getQueryData(key) as { items: unknown[] };
      expect(cached.items, `under ${JSON.stringify(key)}`).toHaveLength(1);
    }
  });
});

describe("useAttention", () => {
  it("asks the service for the limit it is keyed on", async () => {
    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    const { queryClient, wrapper } = harness();

    const { result } = renderHook(() => useAttention(400), { wrapper });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    expect(identityClient.getAttention).toHaveBeenCalledWith(400, [], []);
    expect(
      queryClient
        .getQueryCache()
        .find({ queryKey: ["identity", "resolution", "attention", "tenant-a", 400, [], []] }),
    ).toBeDefined();
  });

  it("asks for the kinds it is keyed on, sorted", async () => {
    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    const { queryClient, wrapper } = harness();

    const { result } = renderHook(
      () => useAttention(400, ["gitlab"], ["no_evidence", "contested"]),
      { wrapper },
    );
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    expect(identityClient.getAttention).toHaveBeenCalledWith(
      400,
      ["gitlab"],
      ["contested", "no_evidence"],
    );
    expect(
      queryClient.getQueryCache().find({
        queryKey: [
          "identity",
          "resolution",
          "attention",
          "tenant-a",
          400,
          ["contested", "no_evidence"],
          ["gitlab"],
        ],
      }),
    ).toBeDefined();
  });

  it("keeps the shorter answer on screen while the longer one is read", async () => {
    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    const { queryClient, wrapper } = harness();
    const { result, rerender } = renderHook(({ limit }) => useAttention(limit), {
      wrapper,
      initialProps: { limit: 200 },
    });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    let resolve: (value: identityClient.AttentionResponse) => void = () => {};
    vi.mocked(identityClient.getAttention).mockReturnValueOnce(
      new Promise((r) => {
        resolve = r;
      }),
    );
    rerender({ limit: 400 });

    expect(result.current.isLoading).toBe(false);
    expect(result.current.data).toBeDefined();
    expect(result.current.isPlaceholderData).toBe(true);
    resolve({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    await waitFor(() => expect(result.current.isPlaceholderData).toBe(false));
    queryClient.clear();
  });
});
