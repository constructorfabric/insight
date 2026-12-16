import { useNavigate } from "@tanstack/react-router";
import { useEffect, useState } from "react";

import { accountKey, type AccountRef } from "@/lib/identities/account-key";
import { type ReviewRow, rowHoldingAccount } from "@/lib/identities/review-rows";
import {
  type IdentitiesSearch,
  usePortalSearch,
  useSetPortalSearch,
} from "@/lib/portal/portal-search";

export interface RowDrawer {
  row: ReviewRow | null;
  open: (accounts: readonly AccountRef[]) => void;
  close: () => void;
}

export function useRowDrawer(
  rows: readonly ReviewRow[],
  shown: readonly ReviewRow[],
  loaded: boolean,
): RowDrawer {
  const { acct } = usePortalSearch();
  const setSearch = useSetPortalSearch();
  const navigate = useNavigate();
  const [seen, setSeen] = useState<string | null>(null);

  const row = loaded && acct ? (rowHoldingAccount(shown, acct) ?? null) : null;
  if (acct && row && seen !== acct) setSeen(acct);
  const missing = loaded && acct !== undefined && row === null;
  const listed = acct !== undefined && rowHoldingAccount(rows, acct) !== undefined;
  const outside = missing && !listed && seen !== acct;
  const hidden = missing && !outside;

  useEffect(() => {
    if (!outside) return;
    void navigate({
      to: "/manage/identities/$mode",
      params: { mode: "find" },
      search: (prev: IdentitiesSearch) => prev,
      replace: true,
    });
  }, [outside, navigate]);
  useEffect(() => {
    if (hidden) setSearch({ acct: undefined }, { replace: true });
  }, [hidden, setSearch]);

  return {
    row,
    open: (accounts) => {
      const [first] = accounts;
      if (first) setSearch({ acct: accountKey(first) }, { replace: true });
    },
    close: () => setSearch({ acct: undefined }, { replace: true }),
  };
}
