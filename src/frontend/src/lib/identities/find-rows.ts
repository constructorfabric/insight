import type { TFunction } from "i18next";

import type { AccountMatch, PersonSummary } from "@/api/identity-client";
import { accountLabel, sourceLabel } from "@/lib/identities/account-display";
import { accountKey } from "@/lib/identities/account-key";
import type { DecidedAccount } from "@/lib/identities/decision";
import {
  isStaged,
  type MatchRow,
  type RowAction,
  type SuggestedMatch,
  samePerson,
} from "@/lib/identities/match-rows";

export function decidedAccount(account: AccountMatch): DecidedAccount {
  return { ...account, bound_to: account.person?.person_id ?? null };
}

function suggestions(account: AccountMatch): SuggestedMatch[] {
  const current = account.person ?? null;
  const byEmail = account.address_holder ?? null;
  if (current && byEmail && samePerson(current, byEmail)) return [{ person: current, hasEmail: true, holds: true }];
  return [
    ...(current ? [{ person: current, hasEmail: false, holds: true }] : []),
    ...(byEmail ? [{ person: byEmail, hasEmail: true, holds: false }] : []),
  ];
}

function accountAction(current: PersonSummary | null, filled: PersonSummary | null): RowAction | null {
  if (!filled || (current && samePerson(current, filled))) return null;
  return { kind: "assign", decision: { kind: "assign", person: filled } };
}

export function accountMatchRow(
  account: AccountMatch,
  pick: PersonSummary | undefined,
  t: TFunction,
): MatchRow {
  const current = account.person ?? null;
  const offered = !current && !account.excluded ? (account.address_holder ?? null) : null;
  const saved = current ?? offered;
  const filled = pick ?? saved;
  const decided = decidedAccount(account);
  const label = accountLabel(account);

  return {
    key: accountKey(account),
    label,
    subject: t("identities.confirm.single_account", { label, source: account.source }),
    detail: sourceLabel(account),
    mark: current?.provisional && !account.bound_by_operator ? t("identities.person.provisional") : null,
    accounts: [decided],
    suggested: suggestions(account),
    filled,
    staged: isStaged(pick, saved),
    offered: offered !== null && filled !== null && samePerson(filled, offered),
    placeholder: t(
      account.excluded ? "identities.accounts.not_a_person" : "identities.table.choose_person",
    ),
    action: accountAction(current, filled),
    offers: { notAPerson: !account.excluded, merge: [], separate: decided },
  };
}
