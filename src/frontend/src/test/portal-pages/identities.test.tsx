import { act, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, onTestFinished, vi } from "vitest";

import * as customClient from "@/api/custom-client";
import * as identityClient from "@/api/identity-client";
import { QUEUE_FIRST_PAGE, QUEUE_MAX_ITEMS } from "@/api/identity-client";
import { accountKey } from "@/lib/identities/account-key";
import { encodePathValue } from "@/lib/portal/path-value";

import { ANN, ANN_ROSTER, person } from "./fixtures";
import {
  accountExists,
  installPortalPages,
  NO_ACCESS,
  renderAt,
  signedInAs,
  waitForPath,
} from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

vi.mock("@tanstack/react-virtual", async () =>
  (await import("@/test/identity-workbench")).virtualizerMock(),
);

installPortalPages();

const ACCOUNT = { source: "github", source_id: "host", account_id: "acme/web" };
const ACCOUNT_PATH = accountPath(ACCOUNT);

function accountPath(account: typeof ACCOUNT): string {
  return `/manage/identities/accounts/${encodePathValue(accountKey(account))}`;
}

describe("identity account paths", () => {
  it("opens one account from its path, with no account key in the search", async () => {
    signedInAs(ANN, { admin: true });
    accountExists(ACCOUNT);
    const { router } = renderAt(ACCOUNT_PATH);

    expect(await screen.findByTestId("page-manage-identities")).toBeInTheDocument();
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(ACCOUNT_PATH);
    expect(router.state.location.search).not.toHaveProperty("acct");
  });

  it("opens an account with reserved characters from its path, after a reload and after Back", async () => {
    const account = { source: "github", source_id: "host:1", account_id: "acme/web:api.v1 100%" };
    const path = accountPath(account);
    signedInAs(ANN, { admin: true });
    accountExists(account);
    const first = renderAt(path);
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
    first.unmount();

    const { router, history } = renderAt(path);
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
    history.push("/manage/identities/find");
    await waitForPath(router, "/manage/identities/find");
    history.back();
    await waitForPath(router, path);
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
  });

  it("keeps find and src and drops kind when an account opens", async () => {
    signedInAs(ANN, { admin: true });
    accountExists(ACCOUNT);
    const { router } = renderAt("/manage/identities/find?find=dev&src=github&kind=no_match");

    expect(await screen.findByTestId("page-manage-identities")).toBeInTheDocument();
    await userEvent.click(await screen.findByRole("button", { name: /^dev@example.com/ }));
    await waitForPath(router, ACCOUNT_PATH);
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
    expect(router.state.location.search).toMatchObject({ find: "dev", src: "github" });
    expect(router.state.location.search).not.toHaveProperty("kind");
  });

  it("returns from an opened account to the list with Back", async () => {
    signedInAs(ANN, { admin: true });
    accountExists(ACCOUNT);
    const { router, history } = renderAt("/manage/identities/find");

    expect(await screen.findByTestId("page-manage-identities")).toBeInTheDocument();
    await userEvent.click(await screen.findByRole("button", { name: /^dev@example.com/ }));
    await waitForPath(router, ACCOUNT_PATH);
    history.back();
    await waitForPath(router, "/manage/identities/find");
    expect(await screen.findByRole("button", { name: /^dev@example.com/ })).toBeInTheDocument();
  });

  it("opens the account when a review link names an account that is not in the queue", async () => {
    signedInAs(ANN, { admin: true });
    accountExists(ACCOUNT);
    const { router, history } = renderAt(
      `${ACCOUNT_PATH.replace("/accounts/", "/review/")}?kind=no_match`,
    );

    await waitForPath(router, ACCOUNT_PATH);
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("kind");
    expect(history.length).toBe(1);
  });
});

function queueOf(length: number) {
  const items = Array.from({ length }, (_, index) => ({
    kind: "no_source_id" as const,
    source: "github",
    source_id: "host",
    account_id: `acct-${index + 1}`,
    email: `user${index + 1}@example.com`,
    username: null,
    candidates: [],
  }));
  vi.mocked(identityClient.getAttention).mockImplementation(async (limit = QUEUE_FIRST_PAGE) => ({
    items: items.slice(0, limit),
    rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    items_truncated: items.length > limit,
  }));
  return items;
}

function reviewPath(account: typeof ACCOUNT): string {
  return accountPath(account).replace("/accounts/", "/review/");
}

describe("the review list", () => {
  it("keeps the selected rows when the reader opens a row and closes it", async () => {
    signedInAs(ANN, { admin: true });
    const [, second] = queueOf(3);
    const { router } = renderAt("/manage/identities");
    const firstRow = { name: /user1@example.com/ };
    await userEvent.click(await screen.findByRole("checkbox", firstRow));
    expect(screen.getByRole("checkbox", firstRow)).toBeChecked();

    await userEvent.click(screen.getByRole("button", { name: /^user2@example.com/ }));
    await waitForPath(router, reviewPath(second!));
    expect(await screen.findByRole("heading", { name: second!.email })).toBeInTheDocument();
    await userEvent.keyboard("{Escape}");
    await waitForPath(router, "/manage/identities");
    expect(screen.getByRole("checkbox", firstRow)).toBeChecked();
    await waitFor(() => {
      expect(screen.getByRole("button", { name: /^user2@example.com/ })).toHaveFocus();
    });
  });

  it("opens the account when Forward returns to a row that left the queue", async () => {
    signedInAs(ANN, { admin: true });
    const [first, ...others] = queueOf(3);
    accountExists(first!);
    const { router, history, queryClient } = renderAt("/manage/identities");
    await userEvent.click(await screen.findByRole("button", { name: /^user1@example.com/ }));
    await waitForPath(router, reviewPath(first!));
    history.back();
    await waitForPath(router, "/manage/identities");

    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: others,
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    await queryClient.invalidateQueries({ queryKey: ["identity", "resolution", "attention"] });
    await waitFor(() => {
      expect(screen.queryByRole("button", { name: /^user1@example.com/ })).not.toBeInTheDocument();
    });
    history.forward();
    await waitForPath(router, accountPath(first!));
  });
});

describe("the Find tab", () => {
  it("stays selected while the next page loads", async () => {
    signedInAs(ANN, { admin: true });
    const { router } = renderAt("/manage/identities/find");
    const findTab = await screen.findByRole("tab", { name: "Find" });
    expect(findTab).toHaveAttribute("aria-selected", "true");

    let release: (() => void) | undefined;
    const next = router.routesByPath["/people/work-profiles"];
    next.update({
      loader: () =>
        new Promise<void>((resolve) => {
          release = resolve;
        }),
    } as never);
    onTestFinished(() => {
      next.update({ loader: undefined } as never);
    });
    act(() => void router.navigate({ to: "/people/work-profiles" }));
    await waitForPath(router, "/people/work-profiles");
    expect(findTab).toBeInTheDocument();
    expect(findTab).toHaveAttribute("aria-selected", "true");
    release?.();
  });
});

describe("a review link to a row past the first queue page", () => {
  it("opens the row", async () => {
    signedInAs(ANN, { admin: true });
    const last = queueOf(QUEUE_FIRST_PAGE + 1).at(-1)!;
    const { router } = renderAt(reviewPath(last));

    expect(await screen.findByRole("heading", { name: last.email })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(reviewPath(last));
  });

  it("opens the row again when the longer queue is already in the cache", async () => {
    signedInAs(ANN, { admin: true });
    const last = queueOf(QUEUE_FIRST_PAGE + 1).at(-1)!;
    const first = renderAt(reviewPath(last));
    expect(await screen.findByRole("heading", { name: last.email })).toBeInTheDocument();
    first.unmount();

    renderAt(reviewPath(last), first.queryClient);
    expect(await screen.findByRole("heading", { name: last.email })).toBeInTheDocument();
  });

  it("opens the account when the complete queue does not hold it", async () => {
    signedInAs(ANN, { admin: true });
    queueOf(QUEUE_MAX_ITEMS + 1);
    accountExists(ACCOUNT);
    const { router } = renderAt(reviewPath(ACCOUNT));

    let sawQueueRow = false;
    await waitFor(() => {
      if (screen.queryByText("user1@example.com")) sawQueueRow = true;
      expect(router.state.location.pathname).toBe(ACCOUNT_PATH);
    });
    expect(sawQueueRow).toBe(false);
    expect(await screen.findByRole("heading", { name: "dev@example.com" })).toBeInTheDocument();
  });

  it("opens the row after Retry when the longer read failed", async () => {
    signedInAs(ANN, { admin: true });
    const last = queueOf(QUEUE_FIRST_PAGE + 1).at(-1)!;
    const answer = vi.mocked(identityClient.getAttention).getMockImplementation()!;
    vi.mocked(identityClient.getAttention).mockImplementation(async (limit, ...rest) => {
      if (limit === QUEUE_MAX_ITEMS) throw new Error("attention");
      return answer(limit, ...rest);
    });
    renderAt(reviewPath(last));
    expect(
      await screen.findByText("The list of accounts to review did not load."),
    ).toBeInTheDocument();

    vi.mocked(identityClient.getAttention).mockImplementation(answer);
    await userEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("heading", { name: last.email })).toBeInTheDocument();
  });

  it("returns to the list, with no longer read, when an open row leaves the queue", async () => {
    signedInAs(ANN, { admin: true });
    const [first, ...others] = queueOf(QUEUE_FIRST_PAGE + 1);
    const { router, queryClient } = renderAt(reviewPath(first!));
    expect(await screen.findByRole("heading", { name: first!.email })).toBeInTheDocument();

    vi.mocked(identityClient.getAttention).mockImplementation(async () => ({
      items: others,
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
      items_truncated: true,
    }));
    await queryClient.invalidateQueries({ queryKey: ["identity", "resolution", "attention"] });
    await waitForPath(router, "/manage/identities");
    expect(vi.mocked(identityClient.getAttention).mock.calls.map(([limit]) => limit)).not.toContain(
      QUEUE_MAX_ITEMS,
    );
  });
});

describe("identity find text in the URL", () => {
  it("updates the search box and the list when the find text in the URL changes", async () => {
    const people = [
      ...ANN_ROSTER,
      person("00000000-0000-4000-8000-0000000000b1", "Alice Example"),
      person("00000000-0000-4000-8000-0000000000b2", "Bob Example"),
    ];
    signedInAs(ANN, { admin: true });
    vi.mocked(identityClient.listPeople).mockImplementation(async (page) => {
      const q = page?.q?.toLowerCase() ?? "";
      const items = people.filter((entry) => entry.display_name?.toLowerCase().includes(q));
      return { items, next_cursor: null };
    });
    vi.mocked(identityClient.searchAccounts).mockImplementation(async (q) => ({
      items: ["alice", "bob"]
        .map((name) => ({
          source: "github",
          source_id: "host",
          account_id: name,
          email: `${name}@example.com`,
          bound_by_operator: false,
        }))
        .filter((account) => account.email.includes(q.toLowerCase())),
      next_cursor: null,
    }));
    const { history } = renderAt("/manage/identities/find?find=Alice");

    const searchBox = { name: /Search people and accounts/ };
    expect(await screen.findByRole("searchbox", searchBox)).toHaveValue("Alice");
    expect(await screen.findByText("Alice Example")).toBeInTheDocument();
    expect(screen.queryByText("Bob Example")).not.toBeInTheDocument();

    history.push("/manage/identities/find?find=Bob");
    await waitFor(() => {
      expect(screen.getByRole("searchbox", searchBox)).toHaveValue("Bob");
    });
    expect(await screen.findByText("Bob Example")).toBeInTheDocument();
    expect(screen.queryByText("Alice Example")).not.toBeInTheDocument();
  });

  it("lists the matches below the message when the account in the path is missing", async () => {
    signedInAs(ANN, { admin: true });
    accountExists(ACCOUNT);
    vi.mocked(identityClient.getAccountBinding).mockRejectedValue(
      new customClient.CustomApiError(404, {}),
    );
    const missing = accountPath({ ...ACCOUNT, account_id: "missing" });
    renderAt(missing);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^dev@example.com/ })).not.toBeInTheDocument();
    await userEvent.type(screen.getByRole("searchbox", { name: /Search people and accounts/ }), "dev");
    expect(await screen.findByRole("button", { name: /^dev@example.com/ })).toBeInTheDocument();
    expect(screen.getByText(NO_ACCESS)).toBeInTheDocument();
  });
});
