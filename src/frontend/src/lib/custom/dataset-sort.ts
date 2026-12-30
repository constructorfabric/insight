import type { DeclaredField } from "@/api/custom-client";
import { ARRIVED, type Ordering } from "@/components/custom/record-table";
import { formatSortParam, parseSortParam } from "@/lib/portal/sort-param";

export function orderingFromSort(raw: string | undefined, fields: readonly DeclaredField[]): Ordering {
  const sort = parseSortParam(raw);
  const known = sort?.key === ARRIVED || fields.some((field) => field.name === sort?.key);
  return sort && known
    ? { by: sort.key, descending: sort.descending }
    : { by: ARRIVED, descending: true };
}

export function sortFromOrdering(next: Ordering): string | undefined {
  if (next.by === ARRIVED && next.descending) return undefined;
  return formatSortParam({ key: next.by, descending: next.descending });
}
