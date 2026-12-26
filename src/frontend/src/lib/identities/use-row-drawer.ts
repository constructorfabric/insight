import { useNavigate, useRouterState } from "@tanstack/react-router";
import { useEffect, useState } from "react";

import { accountKey, type AccountRef } from "@/lib/identities/account-key";
import { type ReviewRow, rowHoldingAccount } from "@/lib/identities/review-rows";
import { identitiesSubject } from "@/lib/portal/identities-path";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalSearch } from "@/lib/portal/portal-search";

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
  const pathname = useRouterState({ select: (state) => state.location.pathname });
  const acct = identitiesSubject(pathname).review;
  const search = usePortalSearch();
  const navigate = useNavigate();
  const [seen, setSeen] = useState<string | null>(null);

  const row = loaded && acct ? (rowHoldingAccount(shown, acct) ?? null) : null;
  if (acct && row && seen !== acct) setSeen(acct);
  const missing = loaded && acct !== undefined && row === null;
  const listed = acct !== undefined && rowHoldingAccount(rows, acct) !== undefined;
  const elsewhere = missing && !listed && seen !== acct;

  useEffect(() => {
    if (!missing) return;
    void navigate({
      ...linkTo({
        zone: "manage",
        item: "identities",
        account: elsewhere ? acct : undefined,
      }),
      search: {
        find: search.find,
        src: search.src,
        kind: elsewhere ? undefined : search.kind,
      },
      replace: true,
    });
  }, [missing, elsewhere, acct, navigate, search.find, search.src, search.kind]);

  return {
    row,
    open: (accounts) => {
      const [first] = accounts;
      if (first) {
        void navigate({
          ...linkTo({ zone: "manage", item: "identities", review: accountKey(first) }),
          search: { find: search.find, src: search.src, kind: search.kind },
        });
      }
    },
    close: () => {
      void navigate({
        ...linkTo({ zone: "manage", item: "identities" }),
        search: { find: search.find, src: search.src, kind: search.kind },
        replace: true,
      });
    },
  };
}
