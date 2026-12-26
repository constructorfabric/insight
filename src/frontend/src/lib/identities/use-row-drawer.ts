import { useNavigate, useRouterState } from "@tanstack/react-router";
import { useEffect, useState } from "react";

import { accountKey, type AccountRef } from "@/lib/identities/account-key";
import { type ReviewRow, rowHoldingAccount } from "@/lib/identities/review-rows";
import type { ReviewQueue } from "@/lib/identities/use-review-queue";
import { identitiesSubject } from "@/lib/portal/thing-on-path";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalSearch } from "@/lib/portal/portal-search";

export interface RowDrawer {
  row: ReviewRow | null;
  looking: boolean;
  linked: boolean;
  open: (accounts: readonly AccountRef[]) => void;
  close: () => void;
}

export function useRowDrawer(
  rows: readonly ReviewRow[],
  shown: readonly ReviewRow[],
  queue: ReviewQueue,
): RowDrawer {
  const pathname = useRouterState({
    select: (state) => state.matches.at(-1)?.pathname ?? state.location.pathname,
  });
  const acct = identitiesSubject(pathname).review;
  const search = usePortalSearch();
  const navigate = useNavigate();
  const [seen, setSeen] = useState<string | null>(null);

  const loaded = queue.data !== undefined;
  const { loadAll, loadingMore } = queue;

  const row = loaded && acct ? (rowHoldingAccount(shown, acct) ?? null) : null;
  if (acct && row && seen !== acct) setSeen(acct);
  if (!acct && seen) setSeen(null);
  const missing = loaded && acct !== undefined && row === null;
  const listed = acct !== undefined && rowHoldingAccount(rows, acct) !== undefined;
  const elsewhere = missing && !listed && seen !== acct;
  const looking = elsewhere && (loadAll !== null || loadingMore);

  useEffect(() => {
    if (looking) loadAll?.();
  }, [looking, loadAll]);

  useEffect(() => {
    if (!missing || looking) return;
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
  }, [missing, looking, elsewhere, acct, navigate, search.find, search.src, search.kind]);

  return {
    row,
    looking,
    linked: acct !== undefined && seen !== acct,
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
