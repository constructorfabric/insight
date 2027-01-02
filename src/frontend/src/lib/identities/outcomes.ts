import type {
  AccountMatch,
  AttentionItem,
  CorrectionItemResult,
  CorrectionResponse,
  PersonSummary,
} from "@/api/identity-client";
import { accountKey } from "@/lib/identities/account-key";
import { normalizePersonId } from "@/lib/metrics/entity";

export type AccountSettlement =
  | { kind: "person"; person: PersonSummary }
  | { kind: "excluded" };

export function combineOutcomes(
  results: readonly CorrectionResponse[],
): CorrectionResponse {
  return {
    applied: results.reduce((sum, r) => sum + r.applied, 0),
    already_decided: results.reduce((sum, r) => sum + r.already_decided, 0),
    items: results.flatMap((r) => r.items),
    new_person_id: results.findLast((r) => r.new_person_id != null)
      ?.new_person_id,
  };
}

export function refusedCount(result: CorrectionResponse): number {
  return result.items.filter((item) => item.outcome === "refused").length;
}

export function fullyDecided(result: CorrectionResponse): boolean {
  return result.applied + result.already_decided === result.items.length;
}

function decidedAccountKeys(
  items: readonly CorrectionItemResult[],
): Set<string> {
  return new Set(
    items
      .filter((item) => item.outcome === "applied" || item.outcome === "already_decided")
      .map(accountKey),
  );
}

export function dropDecided(
  items: AttentionItem[],
  outcomes: readonly CorrectionItemResult[],
): AttentionItem[] {
  const decided = decidedAccountKeys(outcomes);
  if (decided.size === 0) return items;
  return items.filter((item) => !decided.has(accountKey(item)));
}

function settled(account: AccountMatch, settlement: AccountSettlement): AccountMatch {
  switch (settlement.kind) {
    case "person": {
      const { person } = settlement;
      const kept =
        account.person &&
        normalizePersonId(account.person.person_id) === normalizePersonId(person.person_id);
      return {
        ...account,
        person: kept ? account.person : person,
        excluded: false,
        bound_by_operator: true,
      };
    }
    case "excluded":
      return { ...account, person: null, excluded: true, bound_by_operator: true };
  }
}

export function settleAccounts(
  items: AccountMatch[],
  outcomes: readonly CorrectionItemResult[],
  settlements: ReadonlyMap<string, AccountSettlement>,
): AccountMatch[] {
  const decided = decidedAccountKeys(outcomes);
  if (decided.size === 0) return items;
  return items.map((account) => {
    const key = accountKey(account);
    const settlement = decided.has(key) ? settlements.get(key) : undefined;
    return settlement ? settled(account, settlement) : account;
  });
}
