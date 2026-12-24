// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import {
  IdentityApiError,
  type CorrectionResponse,
  type WireAccountRef,
} from "@/api/identity-client";
import { accountKey } from "@/lib/identities/account-key";
import type { Decision } from "@/lib/identities/decision";
import { toastsOf } from "@/test/toast";

const verbs = vi.hoisted(() => ({
  toast: { add: vi.fn() },
  bind: { mutateAsync: vi.fn() },
  exclude: { mutateAsync: vi.fn() },
  detach: { mutateAsync: vi.fn() },
  navigate: vi.fn(),
}));
vi.mock("@tanstack/react-router", () => ({ useNavigate: () => verbs.navigate }));
vi.mock("@gears-frontx/ui-kit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@gears-frontx/ui-kit")>()),
  toast: verbs.toast,
}));
vi.mock("@/queries/identity-resolution", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/queries/identity-resolution")>()),
  useBindAccounts: () => verbs.bind,
  useExcludeAccount: () => verbs.exclude,
  useDetachAccount: () => verbs.detach,
}));

import { useDecide } from "./use-decide";

const SOURCE_ID = "01900000-0000-7000-8000-00000000aa01";
const CAROL = { person_id: "01900000-0000-7000-8000-0000000000c3", display_name: "Carol Chen" };
const ACCOUNTS = ["a1", "a2", "a3"].map((id) => ({
  source: "github",
  source_id: SOURCE_ID,
  account_id: id,
}));

function answer(ids: string[], outcome = "applied"): CorrectionResponse {
  return {
    applied: outcome === "applied" ? ids.length : 0,
    already_decided: outcome === "already_decided" ? ids.length : 0,
    items: ids.map((id) => ({ source: "github", source_id: SOURCE_ID, account_id: id, outcome })),
  };
}

function answerFor(args: { account?: WireAccountRef; bindings?: { account: WireAccountRef }[] }) {
  const ids = args.bindings?.map((b) => b.account.id) ?? (args.account ? [args.account.id] : []);
  return Promise.resolve(answer(ids));
}

type Followed = { actionProps?: { children: string; "aria-label"?: string; onClick: () => void } };
const followUps = () =>
  verbs.toast.add.mock.calls.map(([shown]) => (shown as Followed).actionProps?.children ?? null);

beforeEach(() => {
  verbs.navigate.mockClear();
  verbs.toast.add.mockClear();
  for (const verb of [verbs.bind, verbs.exclude, verbs.detach]) {
    verb.mutateAsync.mockReset();
    verb.mutateAsync.mockImplementation(answerFor);
  }
});

describe("useDecide", () => {
  it("assigns the accounts to a person in one call and says so by name", async () => {
    const { result } = renderHook(() => useDecide());

    const report = await act(() => result.current.decide(ACCOUNTS, { kind: "assign", person: CAROL }));

    expect(verbs.bind.mutateAsync).toHaveBeenCalledTimes(1);
    expect(verbs.bind.mutateAsync.mock.calls[0]?.[0].bindings).toHaveLength(3);
    expect(verbs.bind.mutateAsync.mock.calls[0]?.[0].people).toEqual([CAROL]);
    expect(report?.failure).toBeNull();
    expect(report?.outcome.applied).toBe(3);
    expect(toastsOf(verbs.toast.add, "success").map((t) => t.title)).toEqual([
      "3 accounts assigned to Carol Chen",
    ]);
  });

  it("marks each account as not a person, one call after another", async () => {
    const order: string[] = [];
    verbs.exclude.mutateAsync.mockImplementation(async (args: { account: WireAccountRef }) => {
      order.push(args.account.id);
      return answer([args.account.id]);
    });
    const { result } = renderHook(() => useDecide());

    const report = await act(() => result.current.decide(ACCOUNTS, { kind: "not_a_person" }));

    expect(order).toEqual(["a1", "a2", "a3"]);
    expect(report?.outcome.applied).toBe(3);
    expect(toastsOf(verbs.toast.add, "success").map((t) => t.title)).toEqual([
      "3 accounts marked as not a person",
    ]);
  });

  it("stops at the first call that fails and reports what already changed", async () => {
    verbs.exclude.mutateAsync
      .mockImplementationOnce(answerFor)
      .mockRejectedValueOnce(
        new IdentityApiError(409, { context: { reason: "The account is locked." } }),
      );
    const { result } = renderHook(() => useDecide());

    const report = await act(() => result.current.decide(ACCOUNTS, { kind: "not_a_person" }));

    expect(verbs.exclude.mutateAsync).toHaveBeenCalledTimes(2);
    expect(report?.failure).toBe("The account is locked.");
    expect(report?.outcome.applied).toBe(1);
    expect(toastsOf(verbs.toast.add, "error")).toEqual([
      expect.objectContaining({
        title: "The account is locked.",
        description: "1 account changed before the stop.",
      }),
    ]);
    expect(toastsOf(verbs.toast.add, "success")).toEqual([]);
  });

  it("says in a sentence that only an owner changes the accounts of an owner", async () => {
    verbs.bind.mutateAsync.mockRejectedValueOnce(
      new IdentityApiError(403, { context: { reason: "owner_role_required" } }),
    );
    const { result } = renderHook(() => useDecide());

    const report = await act(() => result.current.decide(ACCOUNTS, { kind: "assign", person: CAROL }));

    const sentence = "Only an owner can change the accounts of an owner.";
    expect(report?.failure).toBe(sentence);
    expect(toastsOf(verbs.toast.add, "error").map((t) => t.title)).toEqual([sentence]);
  });

  it("reports refused accounts as a failure, not a success", async () => {
    verbs.bind.mutateAsync.mockResolvedValue({
      ...answer(["a1"]),
      items: [...answer(["a1"]).items, ...answer(["a2"], "refused").items],
    });
    const { result } = renderHook(() => useDecide());

    const report = await act(() =>
      result.current.decide(ACCOUNTS.slice(0, 2), { kind: "assign", person: CAROL }),
    );

    expect(report?.failure).toBe("1 account was refused. It stays with its person.");
    expect(toastsOf(verbs.toast.add, "success")).toEqual([]);
  });

  it("says nothing changed when every account was already decided", async () => {
    verbs.bind.mutateAsync.mockResolvedValue(answer(["a1"], "already_decided"));
    const { result } = renderHook(() => useDecide());

    await act(() => result.current.decide(ACCOUNTS.slice(0, 1), { kind: "assign", person: CAROL }));

    expect(toastsOf(verbs.toast.add, "success").map((t) => t.title)).toEqual([
      "Already decided — nothing changed.",
    ]);
  });

  it("keeps each account with the person who has it", async () => {
    const { result } = renderHook(() => useDecide());

    await act(() =>
      result.current.decide(
        [{ ...ACCOUNTS[0]!, bound_to: CAROL.person_id }],
        { kind: "keep", person: CAROL },
      ),
    );

    expect(verbs.bind.mutateAsync).toHaveBeenCalledWith({
      bindings: [{ account: { source: "github", source_id: SOURCE_ID, id: "a1" }, person_id: CAROL.person_id }],
      people: [CAROL],
    });
    expect(toastsOf(verbs.toast.add, "success").map((t) => t.title)).toEqual([
      "1 account confirmed for Carol Chen",
    ]);
  });

  it("assigns each account to its own person in one call and counts them", async () => {
    const DAN = { person_id: "01900000-0000-7000-8000-0000000000d4", display_name: "Dan Ito" };
    const [first, second] = ACCOUNTS;
    const people = new Map([
      [accountKey(first!), CAROL],
      [accountKey(second!), DAN],
    ]);
    const { result } = renderHook(() => useDecide());

    await act(() => result.current.decide([first!, second!], { kind: "assign_each", people }));

    expect(verbs.bind.mutateAsync).toHaveBeenCalledWith({
      bindings: [
        { account: { source: "github", source_id: SOURCE_ID, id: "a1" }, person_id: CAROL.person_id },
        { account: { source: "github", source_id: SOURCE_ID, id: "a2" }, person_id: DAN.person_id },
      ],
      people: [CAROL, DAN],
    });
    expect(toastsOf(verbs.toast.add, "success").map((t) => t.title)).toEqual([
      "2 accounts confirmed for the people in their rows",
    ]);
  });

  it("moves an account to a new person", async () => {
    const { result } = renderHook(() => useDecide());

    await act(() => result.current.decide(ACCOUNTS.slice(0, 1), { kind: "separate" }));

    expect(verbs.detach.mutateAsync).toHaveBeenCalledWith({
      account: { source: "github", source_id: SOURCE_ID, id: "a1" },
    });
    expect(toastsOf(verbs.toast.add, "success").map((t) => t.title)).toEqual([
      "1 account moved to a new person",
    ]);
  });

  it("offers to open the person in Find from the success toast, keeping the search", async () => {
    const { result } = renderHook(() => useDecide());
    await act(() => result.current.decide(ACCOUNTS, { kind: "assign", person: CAROL }));

    const [[shown]] = verbs.toast.add.mock.calls as [[Followed]];
    expect(shown.actionProps?.children).toBe("View person");
    expect(shown.actionProps?.["aria-label"]).toBe("View person Carol Chen");
    shown.actionProps?.onClick();

    const [[target]] = verbs.navigate.mock.calls as [[{ params: unknown; search: (prev: object) => object }]];
    expect(target.params).toEqual({ mode: "find" });
    expect(target.search({ find: "carol", src: "github", acct: "github:s1:a1" })).toEqual({
      find: "carol",
      src: "github",
      person: CAROL.person_id,
    });
  });

  it.each<[string, () => Decision]>([
    ["a Confirm", () => ({ kind: "keep", person: CAROL })],
    ["a bulk Confirm to one person", () => ({ kind: "assign_each", people: new Map([[accountKey(ACCOUNTS[0]!), CAROL]]) })],
  ])("names the person in View person after %s", async (_case, decision) => {
    const { result } = renderHook(() => useDecide());
    await act(() => result.current.decide([{ ...ACCOUNTS[0]!, bound_to: CAROL.person_id }], decision()));

    const [[shown]] = verbs.toast.add.mock.calls as [[Followed]];
    expect(shown.actionProps?.["aria-label"]).toBe("View person Carol Chen");
  });

  it("keeps a toast with View person for 10 s, and a toast with no action for the default time", async () => {
    const { result } = renderHook(() => useDecide());
    await act(() => result.current.decide(ACCOUNTS, { kind: "assign", person: CAROL }));
    await act(() => result.current.decide(ACCOUNTS.slice(0, 1), { kind: "not_a_person" }));

    const [[followed], [plain]] = verbs.toast.add.mock.calls as [[{ timeout?: number }], [{ timeout?: number }]];
    expect(followed.timeout).toBe(10_000);
    expect(plain.timeout).toBeUndefined();
  });

  it("offers the new person after Make a separate person", async () => {
    const created = "01900000-0000-7000-8000-0000000000f1";
    verbs.detach.mutateAsync.mockResolvedValue({ ...answer(["a1"]), new_person_id: created });
    const { result } = renderHook(() => useDecide());
    await act(() => result.current.decide(ACCOUNTS.slice(0, 1), { kind: "separate" }));

    (verbs.toast.add.mock.calls[0]?.[0] as Followed).actionProps?.onClick();

    const [[target]] = verbs.navigate.mock.calls as [[{ search: (prev: object) => object }]];
    expect(target.search({})).toMatchObject({ person: created });
  });

  it("offers no follow-up when no single person comes out of the decision", async () => {
    const { result } = renderHook(() => useDecide());
    await act(() => result.current.decide(ACCOUNTS.slice(0, 1), { kind: "not_a_person" }));

    expect(followUps()).toEqual([null]);
  });

  it("starts no second decision while one runs", async () => {
    const answers: Array<() => void> = [];
    verbs.exclude.mutateAsync.mockImplementation(
      (args: { account: WireAccountRef }) =>
        new Promise<CorrectionResponse>((resolve) =>
          answers.push(() => resolve(answer([args.account.id]))),
        ),
    );
    const { result } = renderHook(() => useDecide());

    let first: Promise<unknown> = Promise.resolve();
    let second: Promise<unknown> = Promise.resolve();
    act(() => {
      first = result.current.decide(ACCOUNTS.slice(0, 1), { kind: "not_a_person" });
      second = result.current.decide(ACCOUNTS.slice(1, 2), { kind: "not_a_person" });
    });
    await act(async () => {
      for (const answerOne of answers) answerOne();
      await Promise.all([first, second]);
    });

    expect(verbs.exclude.mutateAsync).toHaveBeenCalledTimes(1);
    expect(await second).toBeNull();
  });

  it("says it is running until the last call answers", async () => {
    let answerLast: (value: CorrectionResponse) => void = () => undefined;
    verbs.exclude.mutateAsync.mockImplementation(
      () => new Promise<CorrectionResponse>((resolve) => (answerLast = resolve)),
    );
    const { result } = renderHook(() => useDecide());

    let pending: Promise<unknown> = Promise.resolve();
    act(() => {
      pending = result.current.decide(ACCOUNTS.slice(0, 1), { kind: "not_a_person" });
    });
    expect(result.current.running).toBe(true);

    await act(async () => {
      answerLast(answer(["a1"]));
      await pending;
    });
    expect(result.current.running).toBe(false);
  });
});
