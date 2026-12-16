import type { AttentionItem, PersonSummary } from "@/api/identity-client";
import { accountLabel } from "@/lib/identities/account-display";
import { accountKey } from "@/lib/identities/account-key";
import { matchesAccountSearch } from "@/lib/identities/account-search";
import type { ReviewKind } from "@/lib/identities/review-kinds";
import { normalizePersonId } from "@/lib/metrics/entity";

export type ReviewReason =
  | "shared_email"
  | "email_on_another_person"
  | "first_sign_in"
  | "roster_no_email"
  | "unknown_email"
  | "no_email"
  | "other";

const REVIEW_REASONS_BY_PRIORITY: readonly ReviewReason[] = [
  "shared_email",
  "email_on_another_person",
  "first_sign_in",
  "roster_no_email",
  "unknown_email",
  "no_email",
  "other",
];

const KIND_OF_REASON: Readonly<Record<ReviewReason, Exclude<ReviewKind, "all"> | null>> = {
  shared_email: "email_conflict",
  email_on_another_person: "email_conflict",
  first_sign_in: "confirm",
  roster_no_email: "confirm",
  unknown_email: "no_match",
  no_email: "no_match",
  other: null,
};

const REASON_OF_KIND: ReadonlyMap<string, ReviewReason> = new Map([
  ["contested", "shared_email"],
  ["binding_conflict", "email_on_another_person"],
  ["provisioned_at_login", "first_sign_in"],
  ["minted_from_roster", "roster_no_email"],
  ["no_source_id", "unknown_email"],
  ["no_evidence", "no_email"],
]);

export interface SuggestedPerson {
  person: PersonSummary;
  holds: boolean;
}

export interface ReviewRow {
  key: string;
  label: string;
  reason: ReviewReason;
  accounts: AttentionItem[];
  people: SuggestedPerson[];
}

function reviewReason(kind: string): ReviewReason {
  return REASON_OF_KIND.get(kind) ?? "other";
}

function priority(item: AttentionItem): number {
  return REVIEW_REASONS_BY_PRIORITY.indexOf(reviewReason(item.kind));
}

function oneItemPerAccount(items: readonly AttentionItem[]): AttentionItem[] {
  const byAccount = new Map<string, AttentionItem>();
  for (const item of items) {
    const key = accountKey(item);
    const seen = byAccount.get(key);
    if (!seen) {
      byAccount.set(key, item);
      continue;
    }
    const [kept, other] = priority(item) < priority(seen) ? [item, seen] : [seen, item];
    byAccount.set(key, { ...kept, candidates: [...kept.candidates, ...other.candidates] });
  }
  return [...byAccount.values()];
}

function rowKey(item: AttentionItem): string {
  const email = item.email?.trim().toLowerCase();
  return email ? `email:${email}` : `account:${accountKey(item)}`;
}

function rowReason(accounts: readonly AttentionItem[]): ReviewReason {
  const reasons = new Set(accounts.map((account) => reviewReason(account.kind)));
  return REVIEW_REASONS_BY_PRIORITY.find((reason) => reasons.has(reason)) ?? "other";
}

function suggestedPeople(accounts: readonly AttentionItem[]): SuggestedPerson[] {
  const holders = new Map<string, string>();
  for (const account of accounts) {
    if (account.bound_to) holders.set(normalizePersonId(account.bound_to), account.bound_to);
  }

  const known = new Map<string, PersonSummary>();
  for (const candidate of accounts.flatMap((account) => account.candidates)) {
    const id = normalizePersonId(candidate.person_id);
    if (!known.has(id)) known.set(id, candidate);
  }
  for (const [id, personId] of holders) {
    if (!known.has(id)) known.set(id, { person_id: personId });
  }

  const people = [...known].map(([id, person]) => ({ person, holds: holders.has(id) }));
  return [...people.filter((p) => p.holds), ...people.filter((p) => !p.holds)];
}

export function reviewRows(items: readonly AttentionItem[]): ReviewRow[] {
  const grouped = new Map<string, AttentionItem[]>();
  for (const item of oneItemPerAccount(items)) {
    const key = rowKey(item);
    const accounts = grouped.get(key);
    if (accounts) accounts.push(item);
    else grouped.set(key, [item]);
  }

  const rows = [...grouped].map(([key, accounts]) => ({
    key,
    label: accountLabel(accounts[0]),
    reason: rowReason(accounts),
    accounts,
    people: suggestedPeople(accounts),
  }));
  return rows.toSorted(
    (left, right) =>
      REVIEW_REASONS_BY_PRIORITY.indexOf(left.reason) -
      REVIEW_REASONS_BY_PRIORITY.indexOf(right.reason),
  );
}

export function inReviewKind(row: ReviewRow, kind: ReviewKind): boolean {
  return kind === "all" || KIND_OF_REASON[row.reason] === kind;
}

export function reviewKindCounts(rows: readonly ReviewRow[]): Record<ReviewKind, number> {
  const counts = { all: rows.length, email_conflict: 0, confirm: 0, no_match: 0 };
  for (const row of rows) {
    const kind = KIND_OF_REASON[row.reason];
    if (kind) counts[kind] += 1;
  }
  return counts;
}

export function matchesReviewSearch(row: ReviewRow, query: string): boolean {
  const term = query.trim().toLowerCase();
  if (term === "") return true;

  const inAccounts = row.accounts.some((account) => matchesAccountSearch(account, term));
  const inPeople = row.people.some(({ person }) =>
    [person.display_name, person.username, person.email].some((value) =>
      value?.toLowerCase().includes(term),
    ),
  );
  return inAccounts || inPeople;
}

export function rowHoldingAccount(
  rows: readonly ReviewRow[],
  key: string,
): ReviewRow | undefined {
  return rows.find((row) => row.accounts.some((account) => accountKey(account) === key));
}
