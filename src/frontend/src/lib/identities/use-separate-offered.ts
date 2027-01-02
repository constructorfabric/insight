import { type DecidedAccount, detachOffered } from "@/lib/identities/decision";
import { usePersonAccounts } from "@/queries/identity-resolution";

export function useSeparateOffered(account: DecidedAccount | undefined): boolean {
  const holder = account?.bound_to ?? null;
  const owned = usePersonAccounts(account ? holder : null);
  return account !== undefined && detachOffered(holder, owned.data?.accounts.length);
}
