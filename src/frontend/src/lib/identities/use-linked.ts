import { useState } from "react";

import type { AccountMatch, PersonSummary } from "@/api/identity-client";
import { accountKey, parseAccountKey } from "@/lib/identities/account-key";
import { normalizePersonId } from "@/lib/metrics/entity";
import { useAccountList, usePersonList } from "@/queries/identity-resolution";

export type Linked<T> = { state: "ready"; subject: T } | { state: "loading" | "failed" | "gone" };

interface Lookup<T> {
  found: T | undefined;
  loading: boolean;
  failed: boolean;
}

function useLinked<T>(wanted: string | null, keyOf: (subject: T) => string, lookup: Lookup<T>) {
  const [kept, setKept] = useState<T | undefined>(undefined);
  const { found, loading, failed } = lookup;
  if (found !== undefined && found !== kept) setKept(found);

  if (wanted === null) return null;
  if (found !== undefined) return { state: "ready", subject: found } as const;
  // INVARIANT: a kept subject shows only for its own link, so a decision never reaches another person or account.
  if (loading && kept !== undefined && keyOf(kept) === wanted) {
    return { state: "ready", subject: kept } as const;
  }
  if (loading) return { state: "loading" } as const;
  return { state: failed ? "failed" : "gone" } as const;
}

const personKey = (person: PersonSummary) => normalizePersonId(person.person_id);

export function useLinkedPerson(
  personId: string | undefined,
  listed: readonly PersonSummary[],
  listPending: boolean,
): Linked<PersonSummary> | null {
  const wanted = personId ? normalizePersonId(personId) : null;
  const inList = listed.find((person) => personKey(person) === wanted);
  const ask = wanted !== null && !inList && !listPending;
  const lookup = usePersonList(ask ? wanted : "", "match", "identities");
  const looked = ask
    ? lookup.data?.pages.flatMap((page) => page.items).find((person) => personKey(person) === wanted)
    : undefined;

  return useLinked(wanted, personKey, {
    found: inList ?? looked,
    loading: listPending || (ask && (lookup.isPending || lookup.isPlaceholderData)),
    failed: lookup.isError,
  });
}

export function useLinkedAccount(
  acct: string | undefined,
  listed: readonly AccountMatch[],
  listPending: boolean,
): Linked<AccountMatch> | null {
  const ref = parseAccountKey(acct);
  const wanted = ref ? accountKey(ref) : (acct ?? null);
  const inList = listed.find((account) => accountKey(account) === wanted);
  const ask = ref !== null && !inList && !listPending;
  const lookup = useAccountList(ask ? ref.account_id : "", "match", ask ? [ref.source] : []);
  const looked = ask
    ? lookup.data?.pages.flatMap((page) => page.items).find((account) => accountKey(account) === wanted)
    : undefined;

  return useLinked(wanted, accountKey, {
    found: inList ?? looked,
    loading: listPending || (ask && (lookup.isPending || lookup.isPlaceholderData)),
    failed: lookup.isError,
  });
}
