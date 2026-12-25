// @vitest-environment jsdom
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createRef } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import type {
  AccountMatch,
  AccountSearchResponse,
  PersonSearchResponse,
  PersonSummary,
} from "@/api/identity-client";
import type { DecideAccounts } from "@/lib/identities/use-decide";
import { accountKey } from "@/lib/identities/account-key";
import { encodePathValue } from "@/lib/portal/path-value";

interface Listing<Page> {
  data: { pages: Page[] } | undefined;
  isPending: boolean;
  isError: boolean;
  isPlaceholderData: boolean;
  hasNextPage: boolean;
  isFetchingNextPage: boolean;
  fetchNextPage: ReturnType<typeof vi.fn>;
  refetch: ReturnType<typeof vi.fn>;
}

const store = vi.hoisted(() => ({
  roster: undefined as unknown as Listing<PersonSearchResponse>,
  personLookups: new Map<string, Listing<PersonSearchResponse>>(),
  accounts: undefined as unknown as Listing<AccountSearchResponse>,
  accountLookups: new Map<string, Listing<AccountSearchResponse>>(),
  searchable: [] as PersonSummary[],
  asked: [] as Array<{ list: string; q: string; intent: string; scope: string }>,
  decide: vi.fn(),
  shownRows: Number.POSITIVE_INFINITY,
  owned: 0,
}));

vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});
vi.mock("@tanstack/react-virtual", async () =>
  (await import("@/test/identity-workbench")).virtualizerMock(() => store.shownRows),
);
vi.mock("@/hooks/use-debounced-value", () => ({
  useDebouncedValue: <T,>(value: T) => value,
}));
vi.mock("@/lib/portal/use-shell-layout", () => ({ useShellLayout: () => "wide" }));
vi.mock("@/lib/identities/use-decide", () => ({
  useDecide: () => ({ decide: store.decide, running: false }),
}));
vi.mock("@/queries/identity-resolution", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/queries/identity-resolution")>()),
  usePersonList: (q: string, intent: string, source?: string) => {
    store.asked.push({ list: "people", q, intent, scope: source ?? "" });
    if (source === "roster") return store.roster;
    if (source === "identities") return store.personLookups.get(q) ?? pending();
    const term = q.trim().toLowerCase();
    const items = store.searchable.filter((each) => each.display_name?.toLowerCase().includes(term));
    return term ? listing([{ items }]) : listing(undefined, { isPending: false });
  },
  useAccountList: (q: string, intent: string, sources: readonly string[]) => {
    store.asked.push({ list: "accounts", q, intent, scope: sources.join(",") });
    return intent === "browse" ? store.accounts : (store.accountLookups.get(q) ?? pending());
  },
  usePersonAccounts: (personId: string | null) => ({
    data: personId ? { person_id: personId, accounts: Array.from({ length: store.owned }) } : undefined,
  }),
}));
vi.mock("@/components/portal/identities/account-panel", () => ({
  AccountPanel: ({ account, onDecide }: { account: AccountMatch; onDecide: DecideAccounts }) => (
    <div>
      <p>account panel {account.account_id}</p>
      <button type="button" onClick={() => void onDecide([account], { kind: "not_a_person" })}>
        Decide
      </button>
    </div>
  ),
}));
vi.mock("@/components/portal/identities/person-panel", () => ({
  PersonPanel: ({
    person,
    onDecide,
    onMerged,
  }: {
    person: PersonSummary;
    onDecide: DecideAccounts;
    onMerged: (kept: PersonSummary) => void;
  }) => (
    <div>
      <p>person panel {person.display_name}</p>
      <button
        type="button"
        onClick={() =>
          void onDecide([{ source: "github", source_id: "s1", account_id: "x" }], {
            kind: "not_a_person",
          })
        }
      >
        Decide
      </button>
      <button type="button" onClick={() => onMerged(FAR)}>
        Merge into Far
      </button>
    </div>
  ),
}));

import { portalRouter } from "@/test/portal-router";

import { FindScope } from "./find-scope";

let made = 0;
function person(name: string, over: Partial<PersonSummary> = {}): PersonSummary {
  made += 1;
  const person_id = `01900000-0000-7000-8000-${String(made).padStart(10, "0")}ab`;
  return { person_id, display_name: name, ...over };
}

const ANN = person("Ann Lee", { job_title: "Designer", email: "ann@example.com" });
const BOB = person("Bob Park");
const FAR = person("Far Away");
const NEAR = person("Near By");

function match(over: Partial<AccountMatch>): AccountMatch {
  return {
    source: "github",
    source_id: "s1",
    account_id: "dev-1",
    email: null,
    username: null,
    display_name: null,
    person: null,
    excluded: false,
    bound_by_operator: false,
    ...over,
  };
}

const ANN_GH = match({ account_id: "ann-gh", email: "ann@example.com", person: BOB });
const BOT = match({ account_id: "ci-bot", source: "gitlab", excluded: true });
const CY = match({ account_id: "cy", email: "cy@example.com" });
const DEE = match({ account_id: "dee", email: "dee@example.com", address_holder: ANN });

function listing<Page>(pages: Page[] | undefined, over: Partial<Listing<Page>> = {}): Listing<Page> {
  return {
    data: pages ? { pages } : undefined,
    isPending: pages === undefined && !over.isError,
    isError: false,
    isPlaceholderData: false,
    hasNextPage: false,
    isFetchingNextPage: false,
    fetchNextPage: vi.fn(),
    refetch: vi.fn(),
    ...over,
  };
}
function pending<Page>(): Listing<Page> {
  return listing<Page>(undefined);
}

// WORKAROUND: the open drawer is modal, so the lists behind it leave the accessibility tree.
const people = () => within(screen.getByRole("list", { name: "People", hidden: true }));
const personRow = (name: RegExp) => people().getByRole("button", { name, hidden: true });
const table = () => within(screen.getByRole("region", { name: "Accounts" }));
const rowOf = (label: string) => {
  const cell = table().getByRole("button", { name: (name) => name.startsWith(label) });
  const row = cell.closest("tr");
  if (!row) throw new Error(`no row for ${label}`);
  return within(row);
};
const picker = (label: string) =>
  screen.getByRole("combobox", { name: (name) => name.startsWith(`Person for ${label} (`) });
const drawer = () => within(screen.getByRole("dialog"));

const clearedSearch = vi.fn();

function renderScope(query = "", sources: readonly string[] = []) {
  const searchRef = createRef<HTMLInputElement>();
  const scope = (nextQuery: string, nextSources: readonly string[]) => (
    <>
      <input ref={searchRef} aria-label="Search" />
      <FindScope
        query={nextQuery}
        sources={nextSources}
        searchRef={searchRef}
        onClearSearch={clearedSearch}
      />
    </>
  );
  const view = render(scope(query, sources));
  const rerender = (nextQuery = query, nextSources = sources) =>
    view.rerender(scope(nextQuery, nextSources));
  return { rerender };
}

const scrolled = vi.fn();

beforeEach(() => {
  scrolled.mockReset();
  Element.prototype.scrollIntoView = function scrollIntoView() {
    scrolled(this);
  };
  portalRouter.reset("/manage/identities/find");
  store.asked = [];
  store.shownRows = Number.POSITIVE_INFINITY;
  store.owned = 0;
  store.roster = listing([{ items: [ANN, BOB] }]);
  store.personLookups = new Map();
  store.accounts = listing([{ items: [ANN_GH, BOT, CY] }]);
  store.accountLookups = new Map();
  store.searchable = [ANN, BOB, FAR];
  store.decide
    .mockReset()
    .mockResolvedValue({ outcome: { applied: 1, already_decided: 0, items: [] }, failure: null });
});

describe("FindScope", () => {
  it("lists the people first, then the accounts in a table with a person for each", () => {
    renderScope();

    expect(screen.getAllByRole("heading", { level: 2 }).map((each) => each.textContent)).toEqual([
      "People",
      "Accounts",
    ]);
    expect(people().getAllByRole("button").map((each) => each.textContent)).toEqual([
      "ALAnn LeeDesigner · ann@example.com",
      "BPBob Park",
    ]);
    expect(picker("ann@example.com")).toHaveTextContent("Bob Park");
    expect(picker("ci-bot")).toHaveTextContent("Not a person");
    expect(picker("cy@example.com")).toHaveTextContent("Choose a person");
    expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("searches the roster with the text and the accounts with the text and the sources", () => {
    renderScope("ann", ["github"]);

    expect(store.asked).toContainEqual({ list: "people", q: "ann", intent: "browse", scope: "roster" });
    expect(store.asked).toContainEqual({ list: "accounts", q: "ann", intent: "browse", scope: "github" });
  });

  it("shows five people, then the rest of the page, then the next page", async () => {
    const seven = ["Al", "Bo", "Cy", "Di", "Ed", "Fy", "Gu"].map((name) => person(name));
    store.roster = listing([{ items: seven }], { hasNextPage: true });
    renderScope();
    expect(people().queryByRole("button", { name: /Fy/ })).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "Show more people" }));
    expect(personRow(/^Fy/)).toHaveFocus();
    expect(personRow(/Gu/)).toBeInTheDocument();
    expect(store.roster.fetchNextPage).not.toHaveBeenCalled();

    await userEvent.click(screen.getByRole("button", { name: "Show more people" }));
    expect(store.roster.fetchNextPage).toHaveBeenCalledOnce();
  });

  it("offers no more people when every person is shown", () => {
    renderScope();

    expect(screen.queryByRole("button", { name: "Show more people" })).not.toBeInTheDocument();
  });

  it("drops a section with no result", () => {
    store.roster = listing([{ items: [] }]);
    const view = renderScope("ci-bot");
    expect(screen.queryByRole("list", { name: "People" })).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Accounts" })).toBeInTheDocument();

    store.roster = listing([{ items: [ANN] }]);
    store.accounts = listing([{ items: [] }]);
    view.rerender("ann");
    expect(screen.getByRole("list", { name: "People" })).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Accounts" })).not.toBeInTheDocument();
  });

  it("says once that there is nothing to show yet", () => {
    store.roster = listing([{ items: [] }]);
    store.accounts = listing([{ items: [] }]);
    renderScope();

    expect(screen.getByText("No people or accounts to show yet.")).toBeInTheDocument();
    expect(screen.queryByRole("heading", { level: 2 })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Clear search" })).not.toBeInTheDocument();
  });

  it("says once that nothing matches the search and offers to clear it", async () => {
    clearedSearch.mockReset();
    store.roster = listing([{ items: [] }]);
    store.accounts = listing([{ items: [] }]);
    renderScope("zzz");

    expect(screen.getByText("No people or accounts match")).toBeInTheDocument();
    expect(screen.queryByRole("heading", { level: 2 })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Clear search" }));
    expect(clearedSearch).toHaveBeenCalledOnce();
  });

  it.each([
    ["no sources", [], "Change the search."],
    ["a sources filter", ["github"], "Change the search or the sources."],
  ])("names only what the admin can change in the empty search with %s", (_case, sources, hint) => {
    store.roster = listing([{ items: [] }]);
    store.accounts = listing([{ items: [] }]);
    renderScope("zzz", sources);

    expect(screen.getByText(hint)).toBeInTheDocument();
  });

  it("opens one person or one account at a time in the drawer and closes it from the link", async () => {
    renderScope();

    await userEvent.click(rowOf("cy@example.com").getByRole("button", { name: /^cy@example\.com/ }));
    expect(drawer().getByRole("heading", { name: "cy@example.com" })).toBeInTheDocument();
    expect(portalRouter.pathname).toBe(`/manage/identities/accounts/${encodePathValue(accountKey(CY))}`);
    expect(portalRouter.navigations.at(-1)).toMatchObject({ replace: true });

    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(portalRouter.pathname).toBe("/manage/identities/find");

    await userEvent.click(personRow(/^Bob Park/));
    expect(drawer().getByRole("heading", { name: "Bob Park" })).toBeInTheDocument();
    expect(portalRouter.pathname).toBe(`/manage/identities/people/${BOB.person_id}`);
  });

  it("describes the open person by job title and email, and the open account by source and id", async () => {
    renderScope();

    await userEvent.click(personRow(/^Ann Lee/));

    expect(screen.getByRole("dialog", { name: "Ann Lee" })).toHaveAccessibleDescription(
      "Designer · ann@example.com",
    );
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());

    await userEvent.click(rowOf("cy@example.com").getByRole("button", { name: /^cy@example\.com/ }));

    expect(screen.getByRole("dialog", { name: "cy@example.com" })).toHaveAccessibleDescription(
      `${CY.source} · ${CY.account_id}`,
    );
  });

  it("marks the open person and the open account in their lists", () => {
    portalRouter.go(`/manage/identities/people/${BOB.person_id}`);
    const view = renderScope();
    expect(personRow(/Bob Park/)).toHaveAttribute("aria-current", "true");
    expect(personRow(/Ann Lee/)).not.toHaveAttribute("aria-current");

    act(() => portalRouter.go(`/manage/identities/accounts/${encodePathValue(accountKey(CY))}`));
    view.rerender();
    const cell = screen.getByRole("button", { name: /^cy@example\.com/, hidden: true });
    expect(cell).toHaveAttribute("aria-expanded", "true");
  });

  it("shows, marks and scrolls to a linked person who is past the first five", () => {
    const seven = ["Al", "Bo", "Cy", "Di", "Ed", "Fy", "Gu"].map((name) => person(name));
    store.roster = listing([{ items: seven }]);
    portalRouter.go(`/manage/identities/people/${seven[6]!.person_id}`);
    renderScope();

    expect(personRow(/Gu/)).toHaveAttribute("aria-current", "true");
    expect(scrolled).toHaveBeenCalledWith(personRow(/Gu/));
    expect(drawer().getByRole("heading", { name: "Gu" })).toBeInTheDocument();
  });

  it("keeps a decided item open", async () => {
    portalRouter.go(`/manage/identities/accounts/${encodePathValue(accountKey(CY))}`);
    renderScope();

    await userEvent.click(drawer().getByRole("button", { name: "Decide" }));

    expect(store.decide).toHaveBeenCalledOnce();
    expect(drawer().getByText("account panel cy")).toBeInTheDocument();
  });

  it("opens the person a merge kept", async () => {
    portalRouter.go(`/manage/identities/people/${ANN.person_id}`);
    renderScope();

    await userEvent.click(drawer().getByRole("button", { name: "Merge into Far" }));

    expect(portalRouter.pathname).toBe(`/manage/identities/people/${FAR.person_id}`);
  });

  it("opens a linked person whatever the case of the id", () => {
    portalRouter.go(`/manage/identities/people/${BOB.person_id.toUpperCase()}`);
    renderScope();

    expect(drawer().getByText("person panel Bob Park")).toBeInTheDocument();
  });

  it("finds a linked person or account that the lists do not hold", () => {
    const far = match({ account_id: "far-1", source: "gitlab", email: "far@example.com" });
    store.personLookups.set(FAR.person_id, listing([{ items: [FAR] }]));
    store.accountLookups.set(
      "far-1",
      listing([{ items: [match({ account_id: "far-10", source: "gitlab" }), far] }]),
    );
    portalRouter.go(`/manage/identities/people/${FAR.person_id}`);
    const view = renderScope();
    expect(store.asked).toContainEqual({ list: "people", q: FAR.person_id, intent: "match", scope: "identities" });
    expect(drawer().getByText("person panel Far Away")).toBeInTheDocument();

    act(() => portalRouter.go(`/manage/identities/accounts/${encodePathValue(accountKey(far))}`));
    view.rerender();
    expect(store.asked).toContainEqual({ list: "accounts", q: "far-1", intent: "match", scope: "gitlab" });
    expect(drawer().getByText("account panel far-1")).toBeInTheDocument();
  });

  it("shows a linked person who is not in the roster when the roster does not load", () => {
    store.roster = listing(undefined, { isError: true });
    store.personLookups.set(FAR.person_id, listing([{ items: [FAR] }]));
    portalRouter.go(`/manage/identities/people/${FAR.person_id}`);
    renderScope();

    expect(drawer().getByText("person panel Far Away")).toBeInTheDocument();
  });

  it("says the link is loading, not that it is gone, while the lookup runs", () => {
    store.roster = pending();
    portalRouter.go(`/manage/identities/people/${FAR.person_id}`);
    const view = renderScope();
    expect(drawer().getByText("Loading the person…")).toBeInTheDocument();

    store.roster = listing([{ items: [ANN, BOB] }]);
    view.rerender();
    expect(drawer().getByText("Loading the person…")).toBeInTheDocument();
    expect(screen.queryByText(/was not found/)).not.toBeInTheDocument();
  });

  it("never shows the last linked person while the next one loads", () => {
    store.personLookups.set(FAR.person_id, listing([{ items: [FAR] }]));
    store.personLookups.set(NEAR.person_id, listing([{ items: [FAR] }], { isPlaceholderData: true }));
    portalRouter.go(`/manage/identities/people/${FAR.person_id}`);
    const view = renderScope();
    expect(drawer().getByText("person panel Far Away")).toBeInTheDocument();

    act(() => portalRouter.go(`/manage/identities/people/${NEAR.person_id}`));
    view.rerender();
    expect(drawer().getByText("Loading the person…")).toBeInTheDocument();
    expect(screen.queryByText("person panel Far Away")).not.toBeInTheDocument();
    expect(screen.queryByText(/was not found/)).not.toBeInTheDocument();

    store.personLookups.set(NEAR.person_id, listing([{ items: [NEAR] }]));
    view.rerender();
    expect(drawer().getByText("person panel Near By")).toBeInTheDocument();
  });

  it.each<[string, string, string]>([
    ["person", `/manage/identities/people/${FAR.person_id}`, "This person was not found. The link may be old."],
    ["account", `/manage/identities/accounts/${encodePathValue("gitlab:s1:gone")}`, "This account was not found. The link may be old."],
  ])("says when a linked %s is not found", (_kind, path, message) => {
    store.personLookups.set(FAR.person_id, listing([{ items: [] }]));
    store.accountLookups.set("gone", listing([{ items: [] }]));
    portalRouter.go(path);
    renderScope();

    expect(drawer().getByText(message)).toBeInTheDocument();
  });

  it("keeps the people and the open account while the accounts load for new sources", () => {
    portalRouter.go(`/manage/identities/accounts/${encodePathValue(accountKey(CY))}`);
    const view = renderScope();
    expect(drawer().getByText("account panel cy")).toBeInTheDocument();

    store.accounts = pending();
    view.rerender("", ["gitlab"]);

    expect(personRow(/Ann Lee/)).toBeInTheDocument();
    expect(drawer().getByText("account panel cy")).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Accounts", hidden: true })).not.toBeInTheDocument();
  });

  it("offers Assign only when the picked person differs from the current one", async () => {
    renderScope();
    expect(rowOf("ann@example.com").queryByRole("button", { name: "Assign ann@example.com" })).not.toBeInTheDocument();

    await userEvent.click(picker("ann@example.com"));
    await userEvent.click(await screen.findByRole("option", { name: /Bob Park/ }));
    expect(rowOf("ann@example.com").queryByRole("button", { name: "Assign ann@example.com" })).not.toBeInTheDocument();

    await userEvent.click(picker("ann@example.com"));
    await userEvent.type(await screen.findByRole("combobox", { name: /^Search people/ }), "far");
    await userEvent.click(await screen.findByRole("option", { name: /Far Away/ }));
    expect(rowOf("ann@example.com").getByRole("button", { name: "Assign ann@example.com" })).toBeInTheDocument();
  });

  it("marks a staged pick as not saved, and Escape on the picker puts the saved person back", async () => {
    renderScope();
    await userEvent.click(picker("ann@example.com"));
    await userEvent.type(await screen.findByRole("combobox", { name: /^Search people/ }), "far");
    await userEvent.click(await screen.findByRole("option", { name: /Far Away/ }));
    expect(picker("ann@example.com")).toHaveAccessibleDescription("Not saved. Press Escape to undo the change.");

    picker("ann@example.com").focus();
    await userEvent.keyboard("{Escape}");

    expect(picker("ann@example.com")).not.toHaveTextContent("Far Away");
    expect(picker("ann@example.com")).not.toHaveAccessibleDescription();
    expect(rowOf("ann@example.com").queryByRole("button", { name: "Assign ann@example.com" })).not.toBeInTheDocument();
  });

  it.each([
    ["an unconfirmed person Insight assigned", true, { provisional: true }, false],
    ["an unconfirmed person an admin assigned", false, { provisional: true }, true],
    ["a confirmed person Insight assigned", false, {}, false],
  ])("marks an account held by %s as unconfirmed: %s", (_case, marked, over, byAdmin) => {
    const holder = person("Jo Doe", over);
    store.accounts = listing([{ items: [match({ account_id: "jo", email: "jo@example.com", person: holder, bound_by_operator: byAdmin })] }]);
    renderScope();

    expect(rowOf("jo@example.com").queryByText("unconfirmed") !== null).toBe(marked);
    expect(rowOf("jo@example.com").queryByRole("button", { name: /^Confirm/ })).not.toBeInTheDocument();
  });

  it("names each row's picker by its account and source", () => {
    renderScope();

    expect(screen.getByRole("combobox", { name: "Person for ann@example.com (github)" })).toBeInTheDocument();
  });

  it("keeps three columns in every account row and puts a staged Assign in the person cell", async () => {
    renderScope();
    const accounts = table();
    const columns = () =>
      accounts.getAllByRole("row").map((row) => {
        const cells = within(row);
        return cells.queryAllByRole("cell").length + cells.queryAllByRole("columnheader").length;
      });
    expect(columns().every((count) => count === 3)).toBe(true);

    await userEvent.click(picker("ann@example.com"));
    await userEvent.type(await screen.findByRole("combobox", { name: /^Search people/ }), "far");
    await userEvent.click(await screen.findByRole("option", { name: /Far Away/ }));

    expect(columns().every((count) => count === 3)).toBe(true);
    const personCell = picker("ann@example.com").closest('[role="cell"]') as HTMLElement;
    expect(within(personCell).getByRole("button", { name: "Assign ann@example.com" })).toBeInTheDocument();
  });

  it("asks before it takes an account from its current person, naming both", async () => {
    renderScope();
    await userEvent.click(picker("ann@example.com"));
    await userEvent.type(await screen.findByRole("combobox", { name: /^Search people/ }), "far");
    await userEvent.click(await screen.findByRole("option", { name: /Far Away/ }));

    await userEvent.click(rowOf("ann@example.com").getByRole("button", { name: "Assign ann@example.com" }));
    const confirm = within(screen.getByRole("alertdialog", { name: "Assign ann@example.com (github) to Far Away?" }));
    expect(confirm.getByText("Bob Park holds this account today. It moves to Far Away.")).toBeInTheDocument();
    expect(store.decide).not.toHaveBeenCalled();

    await userEvent.click(confirm.getByRole("button", { name: "Assign" }));
    expect(store.decide).toHaveBeenCalledWith(
      [expect.objectContaining({ account_id: "ann-gh", bound_to: BOB.person_id })],
      { kind: "assign", person: FAR },
    );
  });

  it("closes the confirm when the account moves to someone else while it is open", async () => {
    const view = renderScope();
    await userEvent.click(picker("ann@example.com"));
    await userEvent.type(await screen.findByRole("combobox", { name: /^Search people/ }), "far");
    await userEvent.click(await screen.findByRole("option", { name: /Far Away/ }));
    await userEvent.click(rowOf("ann@example.com").getByRole("button", { name: "Assign ann@example.com" }));
    expect(screen.getByRole("alertdialog")).toHaveTextContent("Bob Park holds this account today.");

    store.accounts = listing([{ items: [{ ...ANN_GH, person: NEAR }, BOT, CY] }]);
    view.rerender();

    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(store.decide).not.toHaveBeenCalled();
  });

  it("fills the person who has the email of an account with no person and assigns without a confirm", async () => {
    store.accounts = listing([{ items: [DEE] }]);
    renderScope();
    expect(picker("dee@example.com")).toHaveTextContent("Ann Lee");

    await userEvent.click(rowOf("dee@example.com").getByRole("button", { name: "Assign dee@example.com" }));

    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(store.decide).toHaveBeenCalledWith(
      [expect.objectContaining({ account_id: "dee", bound_to: null })],
      { kind: "assign", person: ANN },
    );
  });

  it("marks the person who has the email as suggested, not as unsaved work, and Escape on a later pick puts the suggestion back", async () => {
    store.accounts = listing([{ items: [DEE] }]);
    renderScope();
    expect(picker("dee@example.com")).toHaveAccessibleDescription("Insight suggests this person by email.");
    expect(picker("dee@example.com")).toHaveTextContent(/^SuggestedAnn Lee/);

    await userEvent.click(picker("dee@example.com"));
    await userEvent.type(await screen.findByRole("combobox", { name: /^Search people/ }), "far");
    await userEvent.click(await screen.findByRole("option", { name: /Far Away/ }));
    expect(picker("dee@example.com")).toHaveAccessibleDescription("Not saved. Press Escape to undo the change.");
    picker("dee@example.com").focus();
    await userEvent.keyboard("{Escape}");

    expect(picker("dee@example.com")).toHaveTextContent(/^SuggestedAnn Lee/);
    expect(picker("dee@example.com")).toHaveAccessibleDescription("Insight suggests this person by email.");
  });

  it("puts the focus on the row's picker once its button goes away", async () => {
    store.accounts = listing([{ items: [DEE] }]);
    store.decide.mockImplementation(async () => {
      store.accounts = listing([{ items: [{ ...DEE, person: ANN }] }]);
      return { outcome: { applied: 1, already_decided: 0, items: [] }, failure: null };
    });
    const view = renderScope();

    await userEvent.click(rowOf("dee@example.com").getByRole("button", { name: "Assign dee@example.com" }));
    view.rerender();

    await waitFor(() => expect(picker("dee@example.com")).toHaveFocus());
    expect(rowOf("dee@example.com").queryByRole("button", { name: "Assign dee@example.com" })).not.toBeInTheDocument();
  });

  it.each([
    ["Not a person", "Mark ann@example.com (github) as not a person?", "Mark as not a person", { kind: "not_a_person" }, "You can assign it to a person later."],
    ["Make a separate person", "Make ann@example.com (github) a separate person?", "Make a separate person", { kind: "separate" }, "You can assign it to a person later."],
  ] as const)(
    "asks before %s in a row's menu takes the account from its person, naming that person",
    async (item, title, confirmLabel, decision, final) => {
      store.owned = 2;
      renderScope();

      await userEvent.click(rowOf("ann@example.com").getByRole("button", { name: "More actions for ann@example.com" }));
      await userEvent.click(await screen.findByRole("menuitem", { name: (name) => name.startsWith(item) }));
      const confirm = within(screen.getByRole("alertdialog", { name: title }));
      expect(confirm.getByText((text) => text.endsWith(`Bob Park holds this account today. ${final}`))).toBeInTheDocument();
      expect(store.decide).not.toHaveBeenCalled();

      await userEvent.click(confirm.getByRole("button", { name: confirmLabel }));
      expect(store.decide).toHaveBeenCalledWith(
        [expect.objectContaining({ account_id: "ann-gh", bound_to: BOB.person_id })],
        decision,
      );
    },
  );

  it("leaves Not a person out of the menu of an account that is not a person", async () => {
    renderScope();

    await userEvent.click(rowOf("ci-bot").getByRole("button", { name: "More actions for ci-bot" }));

    expect(await screen.findByRole("menuitem", { name: "Open details" })).toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: "Not a person" })).not.toBeInTheDocument();
  });

  it("says once, above the accounts, when the server held back the suggestions of a page", () => {
    store.accounts = listing([{ items: [ANN_GH] }, { items: [CY], address_holders_withheld: true }]);
    renderScope();

    const line = screen.getAllByText("Suggestions are not available for these results.");
    expect(line).toHaveLength(1);
    expect(line[0]!.compareDocumentPosition(screen.getByRole("region", { name: "Accounts" }))).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );
  });

  it("reads the next page of accounts only when the end of the table comes into view", () => {
    const many = Array.from({ length: 30 }, (_, index) => match({ account_id: `acct-${index}` }));
    store.accounts = listing([{ items: many }], { hasNextPage: true });
    store.shownRows = 12;
    const view = renderScope();
    expect(store.accounts.fetchNextPage).not.toHaveBeenCalled();

    store.shownRows = 30;
    view.rerender();
    expect(store.accounts.fetchNextPage).toHaveBeenCalledOnce();
  });

  it.each<[string, () => { refetch: ReturnType<typeof vi.fn> }, string]>([
    ["people", () => (store.roster = listing(undefined, { isError: true })), "The list of people did not load."],
    ["accounts", () => (store.accounts = listing(undefined, { isError: true })), "Account search failed. Try again."],
  ])("keeps the other section and offers a retry when the %s do not load", async (list, fail, message) => {
    const failing = fail();
    renderScope();

    expect(screen.getByRole("status", { name: message })).toBeInTheDocument();
    if (list === "people") expect(screen.getByRole("region", { name: "Accounts" })).toBeInTheDocument();
    else expect(personRow(/Ann Lee/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: /retry/i }));

    expect(failing.refetch).toHaveBeenCalledOnce();
  });
});
