import type { UsageOrder } from "@/api/usage-client";
import { usePortalSearch } from "@/lib/portal/portal-search";
import { formatSortParam, parseSortParam } from "@/lib/portal/sort-param";
import { effectiveOrder, nextOrder } from "@/lib/portal/usage-sort";
import { useSetPageChoice } from "@/lib/portal/use-set-page-choice";

type UsageSortKey = "sort" | "actions" | "pages" | "feedback";

function orderFromSort<K extends string>(
  raw: string | undefined,
  columns: readonly K[],
): UsageOrder<K> | null {
  const sort = parseSortParam(raw);
  const column = columns.find((known) => known === sort?.key);
  return sort && column ? { sort: column, direction: sort.descending ? "desc" : "asc" } : null;
}

function sortFromOrder<K extends string>(order: UsageOrder<K> | null): string | undefined {
  if (!order) return undefined;
  return formatSortParam({ key: order.sort, descending: order.direction === "desc" });
}

export function useUsageOrder<K extends string>(
  columns: readonly [K, ...K[]],
  urlKey: UsageSortKey,
) {
  const [defaultKey] = columns;
  const setPageChoice = useSetPageChoice();
  const chosen = orderFromSort(usePortalSearch()[urlKey], columns);

  return {
    chosen,
    shown: effectiveOrder(chosen, defaultKey),
    toggle: (key: K) =>
      setPageChoice({ [urlKey]: sortFromOrder(nextOrder(chosen, key, defaultKey)) }),
  };
}
