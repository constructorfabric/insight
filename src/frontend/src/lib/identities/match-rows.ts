import type { TFunction } from "i18next";

import type { AttentionItem, PersonSummary } from "@/api/identity-client";
import { isInactive } from "@/lib/identities/account-display";
import { accountKey, type AccountRef } from "@/lib/identities/account-key";
import { type DecidedAccount, type Decision, peopleOf } from "@/lib/identities/decision";
import { personName, personNames } from "@/lib/identities/person-display";
import type { ReviewRow } from "@/lib/identities/review-rows";
import { normalizePersonId } from "@/lib/metrics/entity";

export interface SuggestedMatch {
  person: PersonSummary;
  hasEmail: boolean;
  holds: boolean;
}

export interface Move {
  from: readonly PersonSummary[];
  count: number;
  among: readonly PersonSummary[];
}

export type RowAction =
  | { kind: "confirm"; decision: Extract<Decision, { kind: "keep" }> }
  | { kind: "assign"; decision: Extract<Decision, { kind: "assign" }> };

export interface RowOffers {
  notAPerson: boolean;
  merge: readonly PersonSummary[];
  separate: DecidedAccount | undefined;
}

export interface MatchRow {
  key: string;
  label: string;
  subject: string;
  detail: string;
  mark: string | null;
  accounts: readonly DecidedAccount[];
  suggested: SuggestedMatch[];
  filled: PersonSummary | null;
  staged: boolean;
  offered: boolean;
  placeholder: string;
  shortPlaceholder?: string;
  action: RowAction | null;
  offers: RowOffers;
}

export function isStaged(pick: PersonSummary | undefined, shown: PersonSummary | null): boolean {
  return pick !== undefined && !(shown && samePerson(pick, shown));
}

export type Picks = ReadonlyMap<string, PersonSummary>;

export function withPick(picks: Picks, key: string, person: PersonSummary | null): Picks {
  const next = new Map(picks);
  if (person) next.set(key, person);
  else next.delete(key);
  return next;
}

export function livePicks(picks: Picks, live: ReadonlySet<string>): Picks | null {
  if ([...picks.keys()].every((key) => live.has(key))) return null;
  return new Map([...picks].filter(([key]) => live.has(key)));
}

export function accountSetKey(row: { key: string; accounts: readonly AccountRef[] }): string {
  return JSON.stringify([row.key, ...row.accounts.map(accountKey).toSorted()]);
}

export function samePerson(left: PersonSummary, right: PersonSummary): boolean {
  return normalizePersonId(left.person_id) === normalizePersonId(right.person_id);
}

export function holdsEvery(person: PersonSummary, accounts: readonly AttentionItem[]): boolean {
  const id = normalizePersonId(person.person_id);
  return (
    accounts.length > 0 &&
    accounts.every((account) => account.bound_to && normalizePersonId(account.bound_to) === id)
  );
}

export function holderId(account: DecidedAccount): string | null {
  return account.bound_to ? normalizePersonId(account.bound_to) : null;
}

function leaves(holder: string, account: DecidedAccount, decision: Decision): boolean {
  switch (decision.kind) {
    case "keep":
      return false;
    case "not_a_person":
    case "separate":
      return true;
    case "assign":
      return holder !== normalizePersonId(decision.person.person_id);
    case "assign_each": {
      const to = decision.people.get(accountKey(account));
      return to !== undefined && holder !== normalizePersonId(to.person_id);
    }
  }
}

function moveOf(
  accounts: readonly DecidedAccount[],
  decision: Decision,
  people: readonly PersonSummary[],
): Move | null {
  const holderOfEachMoved = accounts.flatMap((account) => {
    const holder = holderId(account);
    return holder && leaves(holder, account, decision) ? [holder] : [];
  });
  if (holderOfEachMoved.length === 0) return null;

  const known = new Map(people.map((person) => [normalizePersonId(person.person_id), person]));
  const from = [...new Set(holderOfEachMoved)].map((id) => known.get(id) ?? { person_id: id });
  return { from, count: holderOfEachMoved.length, among: [...people, ...peopleOf(decision)] };
}

const NOBODY_LOSES: Move = { from: [], count: 0, among: [] };

// SAFETY: Not a person and a separate person have no undo, so both ask first even when no person loses an account.
export function askFirst(
  accounts: readonly DecidedAccount[],
  decision: Decision,
  people: readonly PersonSummary[],
): Move | null {
  const move = moveOf(accounts, decision, people);
  if (move) return move;
  return decision.kind === "not_a_person" || decision.kind === "separate" ? NOBODY_LOSES : null;
}

export function holdersChanged(
  snapshot: readonly DecidedAccount[],
  live: readonly DecidedAccount[],
): boolean {
  const now = new Map(live.map((account) => [accountKey(account), holderId(account)]));
  return snapshot.some((account) => now.get(accountKey(account)) !== holderId(account));
}

export function choicesChanged(
  snapshot: ReadonlyMap<string, PersonSummary>,
  live: ReadonlyMap<string, PersonSummary>,
): boolean {
  if (snapshot.size !== live.size) return true;
  return [...snapshot].some(([key, person]) => {
    const now = live.get(key);
    return !now || !samePerson(now, person);
  });
}

function hasEmail(row: ReviewRow): boolean {
  return row.accounts.some((account) => Boolean(account.email?.trim()));
}

function emailHolderIds(row: ReviewRow): Set<string> {
  if (!hasEmail(row)) return new Set();
  return new Set(
    row.accounts.flatMap((account) =>
      account.candidates.map((candidate) => normalizePersonId(candidate.person_id)),
    ),
  );
}

function rowDetail(row: ReviewRow, holders: number, held: string | null, t: TFunction): string {
  const reason = t(`identities.table.reasons.${row.reason}`, { count: holders });
  const [first, ...rest] = [...new Set(row.accounts.map((account) => account.source))];
  const sources = rest.length > 0 ? `${first} +${rest.length}` : first;
  const accounts =
    row.accounts.length === 1 ? first : t("identities.review.row_accounts", { count: row.accounts.length, sources });
  return [reason, held, accounts].filter(Boolean).join(" · ");
}

function heldBy(row: ReviewRow, shown: PersonSummary | null, t: TFunction): string | null {
  const holders = row.people.flatMap(({ person, holds }) => (holds ? [person] : []));
  if (holders.length === 0 || (shown && holders.every((holder) => samePerson(holder, shown)))) return null;
  const name = personNames(holders, t, row.people.map(({ person }) => person));
  return t("identities.table.held_by", { name });
}

function placeholder(
  suggested: readonly SuggestedMatch[],
  t: TFunction,
): Pick<MatchRow, "placeholder" | "shortPlaceholder"> {
  const names = suggested.map(
    ({ person }) => personName(person) ?? t("identities.person.unnamed"),
  );
  const [first, second] = names;
  const sameNames = new Set(names).size < names.length;
  if (first === undefined || second === undefined || sameNames) {
    return { placeholder: t("identities.table.choose_person") };
  }

  const more = names.length - 2;
  return {
    placeholder: more > 0
      ? t("identities.table.either_more", { first, second, count: more })
      : t("identities.table.either", { first, second }),
    shortPlaceholder: t("identities.table.either_short", { count: names.length }),
  };
}

// SAFETY: a record with no email can be an employee on the roster, and the API does not name the roster source. So Not a person is never a one-press action.
function rowAction(row: ReviewRow, filled: PersonSummary | null): RowAction | null {
  if (!filled) return null;
  if (holdsEvery(filled, row.accounts)) return { kind: "confirm", decision: { kind: "keep", person: filled } };
  return { kind: "assign", decision: { kind: "assign", person: filled } };
}

export function matchRow(
  row: ReviewRow,
  pick: PersonSummary | undefined,
  t: TFunction,
): MatchRow {
  const holders = emailHolderIds(row);
  const suggested = row.people.map(({ person, holds }) => ({
    person,
    hasEmail: holders.has(normalizePersonId(person.person_id)),
    holds,
  }));
  const [onlySuggested] = suggested.length === 1 ? suggested : [];
  const named = onlySuggested && personName(onlySuggested.person) ? onlySuggested.person : null;
  const filled = pick ?? named;
  const [onlyAccount] = row.accounts.length === 1 ? row.accounts : [];

  return {
    key: row.key,
    label: row.label,
    subject: row.label,
    detail: rowDetail(row, holders.size, heldBy(row, named, t), t),
    mark: row.accounts.some(isInactive) ? t("identities.review.inactive") : null,
    accounts: row.accounts,
    suggested,
    filled,
    staged: isStaged(pick, named),
    offered: false,
    ...placeholder(suggested, t),
    action: rowAction(row, filled),
    offers: {
      notAPerson: true,
      merge: suggested.length >= 2 ? suggested.map(({ person }) => person) : [],
      separate: onlyAccount,
    },
  };
}

export function heldToday(move: Move | null, accounts: number, t: TFunction): string | null {
  if (!move || move.count === 0) return null;
  const name = personNames(move.from, t, move.among);
  return accounts === 1
    ? t("identities.confirm.held_single", { name })
    : t("identities.confirm.held_several", { name, count: move.count });
}

export function bulkMove(rows: readonly MatchRow[], decision: Decision): Move | null {
  const accounts = rows.flatMap((row) => row.accounts);
  const people = rows.flatMap((row) => row.suggested.map(({ person }) => person));
  return moveOf(accounts, decision, people);
}

export interface BulkConfirm {
  rows: number;
  accounts: DecidedAccount[];
  decision: Extract<Decision, { kind: "assign_each" }>;
  move: Move | null;
}

export function bulkConfirm(rows: readonly MatchRow[]): BulkConfirm {
  const filled = rows.flatMap((row) => (row.filled ? [{ row, person: row.filled }] : []));
  const accounts = filled.flatMap(({ row }) => row.accounts);
  const people = new Map(
    filled.flatMap(({ row, person }) =>
      row.accounts.map((account) => [accountKey(account), person] as const),
    ),
  );
  const decision = { kind: "assign_each", people } as const;
  return { rows: filled.length, accounts, decision, move: bulkMove(rows, decision) };
}
