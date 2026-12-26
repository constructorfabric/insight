import { useViewer } from "@/auth";
import type { UsageOrder } from "@/api/usage-client";
import { pageKey, rememberChoice } from "@/lib/portal/portal-choices";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { formatSortParam, parseSortParam } from "@/lib/portal/sort-param";
import { effectiveOrder, nextOrder } from "@/lib/portal/usage-sort";

type UsageSortKey = "sort" | "actions" | "pages" | "feedback";

function orderFromSort<K extends string>(raw: string | undefined): UsageOrder<K> | null {
  const sort = parseSortParam(raw);
  return sort && { sort: sort.key as K, direction: sort.descending ? "desc" : "asc" };
}

function sortFromOrder<K extends string>(order: UsageOrder<K> | null): string | undefined {
  if (!order) return undefined;
  return formatSortParam({ key: order.sort, descending: order.direction === "desc" });
}

export function useUsageOrder<K extends string>(defaultKey: K, urlKey: UsageSortKey) {
  const { personId } = useViewer();
  const setSearch = useSetPortalSearch();
  const chosen = orderFromSort<K>(usePortalSearch()[urlKey]);

  return {
    chosen,
    shown: effectiveOrder(chosen, defaultKey),
    toggle: (key: K) => {
      const value = sortFromOrder(nextOrder(chosen, key, defaultKey));
      void setSearch({ [urlKey]: value }, { replace: true });
      rememberChoice(personId, urlKey, value, pageKey("/manage/usage"));
    },
  };
}
