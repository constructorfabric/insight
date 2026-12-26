import { useState } from "react";

import { useViewer } from "@/auth";
import type { UsageOrder } from "@/api/usage-client";
import { pageKey, rememberChoice } from "@/lib/portal/portal-choices";
import {
  type PortalSearch,
  usePortalSearch,
  useSetPortalSearch,
} from "@/lib/portal/portal-search";
import { effectiveOrder, nextOrder } from "@/lib/portal/usage-sort";

type UsageSortKey = "sort" | "actions" | "pages" | "feedback";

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

export function useUsageOrder<K extends string>(defaultKey: K, persistKey?: UsageSortKey) {
  const [local, setLocal] = useState<UsageOrder<K> | null>(null);
  const { personId } = useViewer();
  const search = usePortalSearch();
  const setSearch = useSetPortalSearch();
  const chosen = persistKey ? orderFromSort<K>(search[persistKey]) : local;

  return {
    chosen,
    shown: effectiveOrder(chosen, defaultKey),
    toggle: (key: K) => {
      const next = nextOrder(chosen, key, defaultKey);
      if (!persistKey) {
        setLocal(next);
        return;
      }
      const value = sortFromOrder(next, defaultKey);
      setSearch({ [persistKey]: value } as Partial<PortalSearch>, { replace: true });
      rememberChoice(personId, persistKey, value, pageKey("/manage/usage"));
    },
  };
}
