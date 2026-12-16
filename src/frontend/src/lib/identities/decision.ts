import {
  MAX_BINDINGS_PER_CALL,
  toWireAccountRef,
  type PersonSummary,
  type WireAccountRef,
  type WireBinding,
} from "@/api/identity-client";
import { accountKey, type AccountRef } from "@/lib/identities/account-key";

export type Decision =
  | { kind: "assign"; person: PersonSummary }
  | { kind: "assign_each"; people: ReadonlyMap<string, PersonSummary> }
  | { kind: "keep"; person: PersonSummary }
  | { kind: "not_a_person" }
  | { kind: "separate" };

export function peopleOf(decision: Decision): PersonSummary[] {
  switch (decision.kind) {
    case "assign":
    case "keep":
      return [decision.person];
    case "assign_each":
      return [...decision.people.values()];
    case "not_a_person":
    case "separate":
      return [];
  }
}

export interface DecidedAccount extends AccountRef {
  bound_to?: string | null;
}

export type CorrectionCall =
  | { verb: "bind"; bindings: WireBinding[] }
  | { verb: "exclude"; account: WireAccountRef }
  | { verb: "detach"; account: WireAccountRef };

function bindCalls(bindings: readonly WireBinding[]): CorrectionCall[] {
  const calls: CorrectionCall[] = [];
  for (let at = 0; at < bindings.length; at += MAX_BINDINGS_PER_CALL) {
    calls.push({ verb: "bind", bindings: bindings.slice(at, at + MAX_BINDINGS_PER_CALL) });
  }
  return calls;
}

export function correctionCalls(
  accounts: readonly DecidedAccount[],
  decision: Decision,
): CorrectionCall[] {
  switch (decision.kind) {
    case "assign":
      return bindCalls(
        accounts.map((account) => ({
          account: toWireAccountRef(account),
          person_id: decision.person.person_id,
        })),
      );

    case "assign_each":
      return bindCalls(
        accounts.flatMap((account) => {
          const person = decision.people.get(accountKey(account));
          return person
            ? [{ account: toWireAccountRef(account), person_id: person.person_id }]
            : [];
        }),
      );

    case "keep":
      return bindCalls(
        accounts.flatMap((account) =>
          account.bound_to
            ? [{ account: toWireAccountRef(account), person_id: account.bound_to }]
            : [],
        ),
      );

    case "not_a_person":
      return accounts.map((account) => ({
        verb: "exclude",
        account: toWireAccountRef(account),
      }));

    case "separate":
      return accounts.map((account) => ({
        verb: "detach",
        account: toWireAccountRef(account),
      }));
  }
}

export function detachOffered(
  holderId: string | null,
  holderAccountCount: number | undefined
): boolean {
  if (holderId == null) return true;
  return holderAccountCount !== undefined && holderAccountCount > 1;
}
