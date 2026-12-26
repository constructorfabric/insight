import { useState } from "react";

import { useViewer } from "@/auth";
import type { UsageOrder } from "@/api/usage-client";
import { pageKey, rememberChoice } from "@/lib/portal/portal-choices";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { effectiveOrder, nextOrder } from "@/lib/portal/usage-sort";

function orderFromSort<K extends string>(raw: string | undefined): UsageOrder<K> | null {
  if (!raw) return null;
  const direction = raw.startsWith("-") ? "asc" : "desc";
  const sort = (raw.startsWith("-") ? raw.slice(1) : raw) as K;
  if (!sort) return null;
  return { sort, direction };
}

function sortFromOrder<K extends string>(
  order: UsageOrder<K> | null,
  defaultKey: K,
): string | undefined {
  if (!order) return undefined;
  if (order.sort === defaultKey && order.direction === "desc") return undefined;
  return order.direction === "asc" ? `-${order.sort}` : order.sort;
}

export function useUsageOrder<K extends string>(defaultKey: K, persist = false) {
  const [local, setLocal] = useState<UsageOrder<K> | null>(null);
  const { personId } = useViewer();
  const search = usePortalSearch();
  const setSearch = useSetPortalSearch();
  const chosen = persist ? orderFromSort<K>(search.sort) : local;

  return {
    chosen,
    shown: effectiveOrder(chosen, defaultKey),
    toggle: (key: K) => {
      const next = nextOrder(chosen, key, defaultKey);
      if (!persist) {
        setLocal(next);
        return;
      }
      const value = sortFromOrder(next, defaultKey);
      setSearch({ sort: value }, { replace: true });
      rememberChoice(personId, "sort", value, pageKey("/manage/usage"));
    },
  };
}
