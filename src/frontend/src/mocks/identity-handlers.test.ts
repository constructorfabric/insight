import { setupServer } from "msw/node";
import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";

import type {
  AccountBinding,
  AccountSearchResponse,
  AttentionResponse,
  CorrectionResponse,
  PersonAccountEntry,
} from "@/api/identity-client";

import { resetIdentityMock } from "./identity-accounts";
import { identityHandlers } from "./identity-handlers";
import { PEOPLE } from "./registry";

const server = setupServer(...identityHandlers);

beforeAll(() => server.listen({ onUnhandledRequest: "error" }));
afterAll(() => server.close());
beforeEach(() => resetIdentityMock());

const GITHUB = "01900000-0000-7000-8000-00000000aa01";
const GITLAB = "01900000-0000-7000-8000-00000000aa02";
const [CAROL, BOB, ALICE] = PEOPLE;

async function get<T>(path: string): Promise<T> {
  const response = await fetch(new URL(`/api/identity/v1/resolution/${path}`, window.location.href));
  return (await response.json()) as T;
}

async function post(path: string, body: unknown): Promise<CorrectionResponse> {
  const response = await fetch(new URL(`/api/identity/v1/resolution/${path}`, window.location.href), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  return (await response.json()) as CorrectionResponse;
}

const queue = () => get<AttentionResponse>("attention?limit=200");
const listed = async (q: string) =>
  (await get<AccountSearchResponse>(`accounts?q=${encodeURIComponent(q)}&limit=8`)).items;
const detail = (source: string, sourceId: string, id: string) =>
  get<AccountBinding>(`accounts/${source}/${sourceId}/${encodeURIComponent(id)}`);
const ownedBy = async (personId: string) =>
  (await get<{ accounts: PersonAccountEntry[] }>(`persons/${personId}/accounts`)).accounts;
const wire = (source: string, sourceId: string, id: string) => ({ source, source_id: sourceId, id });

describe("the identity mock", () => {
  it("queues one email on three accounts in three sources with two suggested people", async () => {
    const { items } = await queue();

    const shared = items.filter((item) => item.email === "dev42@example.com");
    expect(new Set(shared.map((item) => item.source)).size).toBe(3);
    for (const item of shared) {
      expect(item.candidates.map((person) => person.display_name)).toEqual(["Bob Park", "Carol Chen"]);
    }
  });

  it("queues an assigned account whose email is also on a second person", async () => {
    const { items } = await queue();

    const conflict = items.find((item) => item.kind === "binding_conflict");
    expect(conflict?.bound_to).toBe(ALICE?.person_id);
    expect(conflict?.candidates).toHaveLength(2);
  });

  it("queues at least five accounts with no email", async () => {
    const { items } = await queue();

    expect(items.filter((item) => !item.email && item.kind === "no_evidence").length).toBeGreaterThanOrEqual(5);
  });

  it("counts the rates from the same accounts it lists", async () => {
    const { items, rates } = await queue();

    expect(rates.pending).toBe(items.length);
    expect(rates.excluded).toBe(1);
  });

  it("cuts the queue at the limit and says so", async () => {
    const body = await get<AttentionResponse>("attention?limit=3");

    expect(body.items).toHaveLength(3);
    expect(body.items_truncated).toBe(true);
  });

  it("filters the queue by source and reason", async () => {
    const body = await get<AttentionResponse>("attention?limit=200&source=hr&kind=no_evidence");

    expect(body.items.map((item) => item.account_id)).toEqual(["921"]);
  });

  it("gives an account the same person in the list, its detail and its person's accounts", async () => {
    const [unassigned] = await listed("dev-42");
    expect(unassigned?.person).toBeNull();
    expect((await detail("github", GITHUB, "dev-42")).person_id).toBeNull();

    const [assigned] = await listed("acct-2");
    expect(assigned?.person?.person_id).toBe(BOB?.person_id);
    expect((await ownedBy(BOB?.person_id ?? "")).map((each) => each.account_id)).toContain("acct-2");
    expect((await ownedBy(CAROL?.person_id ?? "")).map((each) => each.account_id)).not.toContain("acct-2");
  });

  it("names the person who holds the email of an account with no person", async () => {
    const accounts = await listed("david.liu");

    const commitEmail = accounts.find((each) => each.source === "gitlab-commit-email");
    expect(commitEmail?.person).toBeNull();
    expect(commitEmail?.address_holder?.display_name).toBe("David Liu");
  });

  it("shows an excluded account as not a person in the list and in its history", async () => {
    const [excluded] = await listed("ci-runner-3");
    const binding = await detail("github", GITHUB, "ci-runner-3");

    expect(excluded?.excluded).toBe(true);
    expect(binding.person_id).toBeNull();
    expect(binding.history[0]?.reason).toBe("operator-exclude");
  });

  describe("after a decision", () => {
    it("assigns an account for every later read", async () => {
      const answer = await post("bind", {
        bindings: [{ account: wire("gitlab", GITLAB, "pm.lee"), person_id: CAROL?.person_id }],
        comment: "",
      });

      expect(answer.items).toEqual([expect.objectContaining({ account_id: "pm.lee", outcome: "applied" })]);
      expect((await queue()).items.map((item) => item.account_id)).not.toContain("pm.lee");
      expect((await detail("gitlab", GITLAB, "pm.lee")).person_id).toBe(CAROL?.person_id);
      expect((await ownedBy(CAROL?.person_id ?? "")).map((each) => each.account_id)).toContain("pm.lee");
      expect((await listed("pm.lee"))[0]?.person?.display_name).toBe("Carol Chen");
    });

    it("answers a repeated assignment as already decided", async () => {
      const binding = { account: wire("gitlab", GITLAB, "pm.lee"), person_id: CAROL?.person_id };
      await post("bind", { bindings: [binding], comment: "" });

      const again = await post("bind", { bindings: [binding], comment: "" });

      expect(again).toMatchObject({ applied: 0, already_decided: 1 });
    });

    it("takes every account of a multi-account assignment out of the queue", async () => {
      await post("bind", {
        bindings: [
          { account: wire("gitlab", GITLAB, "shared-ci"), person_id: CAROL?.person_id },
          { account: wire("gitlab", GITLAB, "build-agent"), person_id: CAROL?.person_id },
        ],
        comment: "",
      });

      const queued = (await queue()).items.map((item) => item.account_id);
      expect(queued).not.toContain("shared-ci");
      expect(queued).not.toContain("build-agent");
      expect(queued).toContain("dev-42");
    });

    it("marks an account as not a person for every later read", async () => {
      await post("exclude", { account: wire("github", GITHUB, "ci-bot-7"), comment: "" });

      expect((await queue()).items.map((item) => item.account_id)).not.toContain("ci-bot-7");
      expect((await queue()).rates.excluded).toBe(2);
      expect((await listed("ci-bot-7"))[0]?.excluded).toBe(true);
    });

    it("takes an excluded account away from its person", async () => {
      await post("exclude", { account: wire("github", GITHUB, "acct-1"), comment: "" });

      expect((await detail("github", GITHUB, "acct-1")).person_id).toBeNull();
      expect((await ownedBy(CAROL?.person_id ?? "")).map((each) => each.account_id)).not.toContain("acct-1");
      expect((await listed("acct-1"))[0]?.person).toBeNull();
    });

    it("gives an excluded account back to a person it is then assigned to", async () => {
      await post("bind", {
        bindings: [{ account: wire("github", GITHUB, "ci-runner-3"), person_id: CAROL?.person_id }],
        comment: "",
      });

      expect((await listed("ci-runner-3"))[0]).toMatchObject({ excluded: false, person: { display_name: "Carol Chen" } });
      expect((await queue()).rates.excluded).toBe(0);
    });

    it("moves a detached account to a new person", async () => {
      const answer = await post("detach", { account: wire("github", GITHUB, "acct-1"), comment: "" });

      expect(answer.new_person_id).toBeTruthy();
      expect((await ownedBy(answer.new_person_id ?? "")).map((each) => each.account_id)).toEqual(["acct-1"]);
      expect((await ownedBy(CAROL?.person_id ?? "")).map((each) => each.account_id)).not.toContain("acct-1");
      expect((await listed("acct-1"))[0]?.person).toMatchObject({ person_id: answer.new_person_id, provisional: true });
    });

    it("gives the duplicate person an account, so a merge of it has something to move", async () => {
      const answer = await post("merge", {
        source_person_id: "01900000-0000-7000-8000-0000000000d2",
        target_person_id: ALICE?.person_id,
        comment: "",
      });

      expect(answer.items.map((item) => item.account_id)).toEqual(["1042"]);
    });

    it("moves every account of a merged person to the person kept", async () => {
      const answer = await post("merge", {
        source_person_id: BOB?.person_id,
        target_person_id: CAROL?.person_id,
        comment: "",
      });

      expect(answer.items.map((item) => item.account_id)).toEqual(["acct-2"]);
      expect(await ownedBy(BOB?.person_id ?? "")).toEqual([]);
      const shared = (await queue()).items.find((item) => item.account_id === "dev-42");
      expect(shared?.candidates.map((person) => person.display_name)).toEqual(["Carol Chen"]);
    });

    it("refuses a decision that names no account", async () => {
      const response = await fetch(new URL("/api/identity/v1/resolution/exclude", window.location.href), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({}),
      });

      expect(response.status).toBe(400);
    });
  });
});
