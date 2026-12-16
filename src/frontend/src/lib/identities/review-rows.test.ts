import { describe, expect, it } from "vitest";

import type { AttentionItem, PersonSummary } from "@/api/identity-client";

import { parseReviewKind, type ReviewKind } from "./review-kinds";
import {
  inReviewKind,
  matchesReviewSearch,
  reviewKindCounts,
  reviewRows,
  rowHoldingAccount,
  type ReviewReason,
} from "./review-rows";

const SOURCE_ID = "01900000-0000-7000-8000-00000000aa01";
const ANN: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000a1",
  display_name: "Ann Lee",
  email: "ann.lee@example.com",
};
const BOB: PersonSummary = {
  person_id: "01900000-0000-7000-8000-0000000000b2",
  display_name: "Bob Park",
  username: "bpark",
};

function item(over: Partial<AttentionItem>): AttentionItem {
  return {
    kind: "contested",
    source: "github",
    source_id: SOURCE_ID,
    account_id: "acct-1",
    email: null,
    username: null,
    candidates: [],
    ...over,
  };
}

describe("reviewRows", () => {
  it("makes one row of every account that shares an email, whatever its case or padding", () => {
    const rows = reviewRows([
      item({ account_id: "a1", email: "Ann.Lee@example.com" }),
      item({ account_id: "a2", source: "gitlab", email: " ann.lee@EXAMPLE.com " }),
      item({ account_id: "a3", email: "bob@example.com" }),
    ]);

    expect(rows.map((row) => [row.key, row.accounts.map((a) => a.account_id)])).toEqual([
      ["email:ann.lee@example.com", ["a1", "a2"]],
      ["email:bob@example.com", ["a3"]],
    ]);
  });

  it("gives an account with no email a row of its own", () => {
    const rows = reviewRows([
      item({ account_id: "ci-1", username: "ci-1" }),
      item({ account_id: "ci-2", username: "ci-2", email: "  " }),
    ]);

    expect(rows.map((row) => row.key)).toEqual([
      `account:github:${SOURCE_ID}:ci-1`,
      `account:github:${SOURCE_ID}:ci-2`,
    ]);
  });

  it.each<[string, Partial<AttentionItem>, string]>([
    ["the email", { email: "ann@example.com", username: "ann" }, "ann@example.com"],
    ["the username without an email", { username: "ann", display_name: "Ann" }, "ann"],
    ["the display name without a username", { display_name: "Ann Lee" }, "Ann Lee"],
    ["the account id without any name", { account_id: "874" }, "874"],
  ])("labels a row by %s", (_case, over, label) => {
    expect(reviewRows([item(over)])[0]?.label).toBe(label);
  });

  it.each<[string, string[], ReviewReason]>([
    ["two people with the email", ["contested"], "shared_email"],
    ["an email on another person", ["binding_conflict"], "email_on_another_person"],
    ["a first sign-in", ["provisioned_at_login"], "first_sign_in"],
    ["a roster record with no email", ["minted_from_roster"], "roster_no_email"],
    ["an email nobody has", ["no_source_id"], "unknown_email"],
    ["no email", ["no_evidence"], "no_email"],
    ["a kind this screen does not know", ["something_new"], "other"],
    ["a prototype key as a kind", ["constructor"], "other"],
    ["the highest-priority kind of its accounts", ["no_source_id", "contested"], "shared_email"],
    ["a known kind over an unknown one", ["something_new", "provisioned_at_login"], "first_sign_in"],
  ])("files a row under %s", (_case, kinds, reason) => {
    const rows = reviewRows(
      kinds.map((kind, at) => item({ kind, account_id: `a${at}`, email: "x@example.com" })),
    );

    expect(rows.map((row) => row.reason)).toEqual([reason]);
  });

  it.each([
    ["contested", "binding_conflict", "shared_email"],
    ["binding_conflict", "provisioned_at_login", "email_on_another_person"],
    ["provisioned_at_login", "binding_conflict", "email_on_another_person"],
  ])(
    "counts an account the list names as %s and %s once, under its higher reason",
    (first, second, reason) => {
      const rows = reviewRows([
        item({ kind: first, email: "x@example.com", candidates: [ANN] }),
        item({ kind: "no_source_id", account_id: "acct-2", email: "x@example.com" }),
        item({ kind: second, email: "x@example.com", candidates: [BOB] }),
      ]);

      expect(rows).toHaveLength(1);
      expect(rows[0]?.reason).toBe(reason);
      expect(rows[0]?.accounts.map((account) => account.account_id)).toEqual([
        "acct-1",
        "acct-2",
      ]);
      expect(rows[0]?.people.map(({ person }) => person.display_name).sort()).toEqual([
        "Ann Lee",
        "Bob Park",
      ]);
    },
  );

  it("suggests every distinct person once, the person who has the accounts first", () => {
    const [row] = reviewRows([
      item({ account_id: "a1", email: "x@example.com", candidates: [ANN, BOB] }),
      item({
        account_id: "a2",
        email: "x@example.com",
        bound_to: BOB.person_id.toUpperCase(),
        candidates: [{ ...BOB, person_id: BOB.person_id.toUpperCase() }],
      }),
    ]);

    expect(row?.people).toEqual([
      { person: BOB, holds: true },
      { person: ANN, holds: false },
    ]);
  });

  it("still suggests a holder the server sent no card for", () => {
    const [row] = reviewRows([
      item({ email: "x@example.com", bound_to: ANN.person_id, candidates: [BOB] }),
    ]);

    expect(row?.people).toEqual([
      { person: { person_id: ANN.person_id }, holds: true },
      { person: BOB, holds: false },
    ]);
  });

  it("keeps the server's order of rows and of the accounts in a row", () => {
    const rows = reviewRows([
      item({ account_id: "b1", email: "b@example.com" }),
      item({ account_id: "a1", email: "a@example.com" }),
      item({ account_id: "b0", email: "b@example.com" }),
    ]);

    expect(rows.map((row) => row.accounts.map((a) => a.account_id))).toEqual([
      ["b1", "b0"],
      ["a1"],
    ]);
  });
});

describe("the order of rows", () => {
  it("keeps the server's order inside a reason", () => {
    const rows = reviewRows([
      item({ kind: "no_evidence", account_id: "ci-1", username: "ci-1" }),
      item({ kind: "contested", account_id: "a1", email: "a@example.com" }),
      item({ kind: "no_evidence", account_id: "ci-2", username: "ci-2" }),
      item({ kind: "unknown_kind", account_id: "z", email: "z@example.com" }),
    ]);

    expect(rows.map((row) => row.label)).toEqual(["a@example.com", "ci-1", "ci-2", "z@example.com"]);
  });

  it("puts the rows in the order an admin works them, whatever order the server sent", () => {
    const kinds = [
      "something_new",
      "no_evidence",
      "no_source_id",
      "minted_from_roster",
      "provisioned_at_login",
      "binding_conflict",
      "contested",
    ];
    const rows = reviewRows(kinds.map((kind) => item({ kind, account_id: kind })));

    expect(rows.map((row) => row.reason)).toEqual([
      "shared_email",
      "email_on_another_person",
      "first_sign_in",
      "roster_no_email",
      "unknown_email",
      "no_email",
      "other",
    ]);
  });
});

describe("review kinds", () => {
  const rows = reviewRows(
    [
      "contested",
      "binding_conflict",
      "provisioned_at_login",
      "minted_from_roster",
      "no_source_id",
      "no_evidence",
      "something_new",
    ].map((kind) => item({ kind, account_id: kind })),
  );
  const shown = (kind: ReviewKind) =>
    rows.filter((row) => inReviewKind(row, kind)).map((row) => row.reason);

  it.each<[ReviewKind, ReviewReason[]]>([
    ["email_conflict", ["shared_email", "email_on_another_person"]],
    ["confirm", ["first_sign_in", "roster_no_email"]],
    ["no_match", ["unknown_email", "no_email"]],
  ])("shows under %s only the rows of its reasons", (kind, reasons) => {
    expect(shown(kind)).toEqual(reasons);
  });

  it("shows every row under all, a reason this screen does not know included", () => {
    expect(shown("all")).toHaveLength(7);
  });

  it("counts the rows of each kind", () => {
    expect(reviewKindCounts(rows)).toEqual({ all: 7, email_conflict: 2, confirm: 2, no_match: 2 });
  });

  it.each([
    ["confirm", "confirm"],
    ["no_match", "no_match"],
    [undefined, "all"],
    ["bound", "all"],
    ["constructor", "all"],
  ])("reads the kind %j from a link as %s", (value, kind) => {
    expect(parseReviewKind(value)).toBe(kind);
  });
});

describe("matchesReviewSearch", () => {
  const [row] = reviewRows([
    item({
      account_id: "dev-42",
      source: "gitlab-commit-email",
      email: "dev42@example.com",
      username: "devfortytwo",
      candidates: [ANN, BOB],
    }),
  ]);
  if (!row) throw new Error("the fixture makes one row");

  it.each([
    ["a blank query", "  ", true],
    ["the email, in any case", "DEV42@", true],
    ["the username", "fortytwo", true],
    ["the account id", "dev-4", true],
    ["a segment of the source", "commit", true],
    ["a suggested person's name", "ann l", true],
    ["a suggested person's username", "bpar", true],
    ["a suggested person's email", "lee@example", true],
    ["nothing on the row", "zzz", false],
  ])("matches %s", (_case, query, matches) => {
    expect(matchesReviewSearch(row, query), `query: ${JSON.stringify(query)}`).toBe(matches);
  });
});

describe("rowHoldingAccount", () => {
  it("finds the row by any of its accounts and nothing for an account it lacks", () => {
    const rows = reviewRows([
      item({ account_id: "a1", email: "a@example.com" }),
      item({ account_id: "a2", email: "a@example.com" }),
    ]);

    expect(rowHoldingAccount(rows, `github:${SOURCE_ID}:a2`)?.key).toBe("email:a@example.com");
    expect(rowHoldingAccount(rows, `github:${SOURCE_ID}:a3`)).toBeUndefined();
  });
});
