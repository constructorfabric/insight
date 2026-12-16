import { describe, expect, it } from "vitest";

import i18n from "@/i18n";
import type { AttentionItem, PersonSummary } from "@/api/identity-client";
import { accountKey } from "@/lib/identities/account-key";
import { correctionCalls } from "@/lib/identities/decision";
import { reviewRows } from "@/lib/identities/review-rows";

import { askFirst, bulkConfirm, heldToday, livePicks, matchRow, type RowAction } from "./match-rows";

const t = i18n.t.bind(i18n);
const SOURCE_ID = "01900000-0000-7000-8000-00000000aa01";
const ANN: PersonSummary = { person_id: "01900000-0000-7000-8000-0000000000a1", display_name: "Ann Lee" };
const BOB: PersonSummary = { person_id: "01900000-0000-7000-8000-0000000000b2", display_name: "Bob Park" };
const CY: PersonSummary = { person_id: "01900000-0000-7000-8000-0000000000c3", display_name: "Cy Ott" };
const NAMELESS: PersonSummary = { person_id: "01900000-0000-7000-8000-0000000000d4" };
const ANN_TWIN: PersonSummary = { person_id: "01900000-0000-7000-8000-0000000000e5", display_name: "Ann Lee" };

function item(over: Partial<AttentionItem>): AttentionItem {
  return {
    kind: "no_source_id",
    source: "github",
    source_id: SOURCE_ID,
    account_id: "a1",
    email: "x@example.com",
    username: null,
    candidates: [],
    ...over,
  };
}

function rowOf(...items: AttentionItem[]) {
  const [row] = reviewRows(items);
  if (!row) throw new Error("the fixture makes one row");
  return row;
}

function actionName(action: RowAction | null): string | null {
  if (!action) return null;
  if (action.kind === "assign") return `assign ${action.decision.person.display_name ?? "?"}`;
  return action.kind;
}

describe("matchRow", () => {
  it.each<[string, AttentionItem[], string]>([
    ["one account by its reason and source", [item({})], "nobody has this email · github"],
    [
      "several accounts by reason, count and distinct sources",
      [
        item({ kind: "contested", candidates: [ANN, BOB] }),
        item({ kind: "contested", account_id: "a2", source: "gitlab", candidates: [ANN] }),
        item({ kind: "contested", account_id: "a3", candidates: [BOB] }),
      ],
      "2 people have this email · 3 accounts · github +1",
    ],
    [
      "the people who have the email, not the person who has the accounts",
      [item({ kind: "contested", bound_to: CY.person_id, candidates: [ANN, BOB] })],
      "2 people have this email · held by an unnamed person · github",
    ],
    [
      "the person who holds the accounts when the picker leaves them out",
      [item({ kind: "binding_conflict", bound_to: ANN.person_id, candidates: [ANN, BOB] })],
      "another person has this email · held by Ann Lee · github",
    ],
    [
      "the job title of a holder who shares a name with another suggested person",
      [item({ kind: "binding_conflict", bound_to: ANN.person_id, candidates: [{ ...ANN, job_title: "Designer" }, ANN_TWIN] })],
      "another person has this email · held by Ann Lee (Designer) · github",
    ],
    [
      "no holder when the picker already shows the holder",
      [item({ kind: "provisioned_at_login", bound_to: ANN.person_id, candidates: [ANN] })],
      "created at first sign-in · github",
    ],
    ["a first sign-in", [item({ kind: "provisioned_at_login" })], "created at first sign-in · github"],
    ["a roster record", [item({ kind: "minted_from_roster", email: null })], "roster record with no email · github"],
    ["no email", [item({ kind: "no_evidence", email: null })], "no email · github"],
    ["an email on another person", [item({ kind: "binding_conflict" })], "another person has this email · github"],
  ])("describes %s on the second line, reason first so a cut never hides it", (_case, items, detail) => {
    expect(matchRow(rowOf(...items), undefined, t).detail).toBe(detail);
  });

  it.each<[string, AttentionItem[], PersonSummary | undefined, string | null, string | null]>([
    [
      "fills the one suggested person and confirms when they have every account",
      [item({ kind: "provisioned_at_login", bound_to: ANN.person_id, candidates: [ANN] })],
      undefined,
      "Ann Lee",
      "confirm",
    ],
    [
      "fills the one suggested person and assigns when they have no account",
      [item({ candidates: [ANN] })],
      undefined,
      "Ann Lee",
      "assign Ann Lee",
    ],
    [
      "assigns when the person has only some of the accounts",
      [
        item({ bound_to: ANN.person_id, candidates: [ANN] }),
        item({ account_id: "a2", bound_to: null }),
      ],
      undefined,
      "Ann Lee",
      "assign Ann Lee",
    ],
    [
      "leaves the person empty when the one suggested person has no name",
      [item({ kind: "provisioned_at_login", bound_to: NAMELESS.person_id })],
      undefined,
      null,
      null,
    ],
    [
      "leaves the person empty when two people are suggested",
      [item({ kind: "contested", candidates: [ANN, BOB] })],
      undefined,
      null,
      null,
    ],
    [
      "leaves the person empty when it names the holder beside another suggested person",
      [item({ kind: "binding_conflict", bound_to: ANN.person_id, candidates: [ANN, BOB] })],
      undefined,
      null,
      null,
    ],
    [
      "confirms a pick of the person who has every account",
      [item({ kind: "binding_conflict", bound_to: BOB.person_id, candidates: [ANN] })],
      BOB,
      "Bob Park",
      "confirm",
    ],
    [
      "assigns a pick that takes the accounts from the person who has them",
      [item({ kind: "provisioned_at_login", bound_to: BOB.person_id, candidates: [BOB] })],
      ANN,
      "Ann Lee",
      "assign Ann Lee",
    ],
    [
      "assigns a pick from outside the suggestions",
      [item({ kind: "contested", candidates: [ANN, BOB] })],
      CY,
      "Cy Ott",
      "assign Cy Ott",
    ],
    [
      "offers no action until a person is picked when nobody is suggested and the row has an email",
      [item({})],
      undefined,
      null,
      null,
    ],
    [
      "offers no action until a person is picked when nobody is suggested and the row has no email",
      [item({ kind: "no_evidence", email: null, username: "ci-bot" })],
      undefined,
      null,
      null,
    ],
    [
      "offers no action until a person is picked on a record with no email from a roster of any name",
      [item({ kind: "no_evidence", source: "bamboohr", email: null, username: "nadia" })],
      undefined,
      null,
      null,
    ],
    [
      "assigns a pick on a row with no email",
      [item({ kind: "no_evidence", email: null, username: "ci-bot" })],
      ANN,
      "Ann Lee",
      "assign Ann Lee",
    ],
  ])("%s", (_case, items, pick, filled, action) => {
    const row = matchRow(rowOf(...items), pick, t);

    expect(row.filled?.display_name ?? null).toBe(filled);
    expect(actionName(row.action)).toBe(action);
  });

  it("keeps the accounts with their person on confirm", () => {
    const row = matchRow(
      rowOf(item({ kind: "provisioned_at_login", bound_to: ANN.person_id, candidates: [ANN] })),
      undefined,
      t,
    );

    expect(row.action).toEqual({ kind: "confirm", decision: { kind: "keep", person: ANN } });
  });

  it.each<[string, PersonSummary[], string]>([
    ["asks for a person when nobody is suggested", [], "Choose a person"],
    ["names two suggested people", [ANN, BOB], "Choose Ann Lee or Bob Park"],
    ["counts the people past two", [ANN, BOB, CY], "Choose Ann Lee or Bob Park +1"],
    ["names a person with no name as unnamed", [NAMELESS, BOB], "Choose Unnamed person or Bob Park"],
    ["asks for a person when two share a name", [ANN, ANN_TWIN], "Choose a person"],
    ["asks for a person when two of three share a name", [ANN, ANN_TWIN, BOB], "Choose a person"],
  ])("%s in the empty picker", (_case, candidates, placeholder) => {
    const row = matchRow(rowOf(item({ kind: "contested", candidates })), undefined, t);

    expect(row.placeholder).toBe(placeholder);
  });

  it("asks for a person when two suggested people share a name on a row with no email", () => {
    const row = matchRow(
      rowOf(item({ kind: "minted_from_roster", email: null, candidates: [ANN, ANN_TWIN] })),
      undefined,
      t,
    );

    expect(row.placeholder).toBe("Choose a person");
  });

  it("notes the suggested people who have the email, not the person who only has the accounts", () => {
    const row = matchRow(
      rowOf(item({ kind: "binding_conflict", bound_to: BOB.person_id, candidates: [ANN] })),
      undefined,
      t,
    );

    expect(row.suggested.map(({ person, hasEmail }) => [person.person_id, hasEmail])).toEqual([
      [BOB.person_id, false],
      [ANN.person_id, true],
    ]);
  });

  it("notes nobody as having the email on a row with no email", () => {
    const row = matchRow(
      rowOf(item({ kind: "minted_from_roster", email: null, bound_to: ANN.person_id, candidates: [ANN] })),
      undefined,
      t,
    );

    expect(row.suggested.map(({ hasEmail }) => hasEmail)).toEqual([false]);
  });

  it.each([
    [null, false],
    ["Active", false],
    ["Inactive", true],
  ])("marks a row with an account of status %j as inactive: %s", (status, inactive) => {
    expect(matchRow(rowOf(item({ status })), undefined, t).mark).toBe(inactive ? "inactive" : null);
  });
});

describe("livePicks", () => {
  const picks = new Map([["a", ANN], ["b", BOB]]);

  it("keeps only the picks of rows still on screen", () => {
    expect(livePicks(picks, new Set(["a"]))).toEqual(new Map([["a", ANN]]));
  });

  it("answers null when every pick is still on screen, so nothing re-renders", () => {
    expect(livePicks(picks, new Set(["a", "b", "c"]))).toBeNull();
  });
});

describe("askFirst", () => {
  it("tells the holder apart from a person of the same name that the accounts move to", () => {
    const holder = { ...ANN, job_title: "Designer" };
    const move = askFirst([item({ bound_to: ANN.person_id })], { kind: "assign", person: ANN_TWIN }, [holder]);

    expect(heldToday(move, 1, t)).toBe("Ann Lee (Designer) holds this account today.");
  });

  it.each<[string, AttentionItem[], string]>([
    [
      "names the person an assign takes the account from",
      [item({ kind: "provisioned_at_login", bound_to: BOB.person_id, candidates: [BOB] })],
      "Bob Park holds this account today.",
    ],
    [
      "names every person an assign takes accounts from and counts only their accounts",
      [
        item({ bound_to: BOB.person_id, candidates: [BOB] }),
        item({ account_id: "a2", bound_to: CY.person_id, candidates: [CY] }),
        item({ account_id: "a3" }),
      ],
      "Today 2 of these accounts belong to Bob Park and Cy Ott.",
    ],
  ])("%s", (_case, items, held) => {
    const row = rowOf(...items);
    const move = askFirst(row.accounts, { kind: "assign", person: ANN }, row.people.map(({ person }) => person));

    expect(heldToday(move, row.accounts.length, t)).toBe(held);
  });

  it("asks before not a person and a new person even when nobody loses an account", () => {
    const accounts = [item({ bound_to: null })];

    expect(askFirst(accounts, { kind: "not_a_person" }, [])).not.toBeNull();
    expect(askFirst(accounts, { kind: "separate" }, [])).not.toBeNull();
    expect(askFirst(accounts, { kind: "assign", person: ANN }, [])).toBeNull();
  });
});

describe("bulkConfirm", () => {
  it("assigns each account of a filled row to that row's person and leaves out empty rows", () => {
    const rows = reviewRows([
      item({ account_id: "a1", email: "a@example.com", candidates: [ANN] }),
      item({ account_id: "a2", email: "a@example.com" }),
      item({ account_id: "b1", email: "b@example.com", kind: "contested", candidates: [ANN, BOB] }),
      item({ account_id: "c1", email: "c@example.com", kind: "contested", candidates: [ANN, BOB] }),
    ]);
    const picks = new Map([["email:c@example.com", CY]]);
    const shown = rows.map((row) => matchRow(row, picks.get(row.key), t));

    const bulk = bulkConfirm(shown);

    expect(bulk.rows).toBe(2);
    expect(bulk.accounts.map(accountKey)).not.toContain(accountKey(item({ account_id: "b1" })));
    expect(correctionCalls(bulk.accounts, bulk.decision)).toEqual([
      {
        verb: "bind",
        bindings: [
          { account: { source: "github", source_id: SOURCE_ID, id: "c1" }, person_id: CY.person_id },
          { account: { source: "github", source_id: SOURCE_ID, id: "a1" }, person_id: ANN.person_id },
          { account: { source: "github", source_id: SOURCE_ID, id: "a2" }, person_id: ANN.person_id },
        ],
      },
    ]);
  });
});
