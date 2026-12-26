import { useViewer } from "@/auth";
import {
  orderFromSort,
  sortFromOrder,
  type RowOrder,
} from "@/lib/custom/row-order";
import { pageKey, rememberChoice, usePagePath } from "@/lib/portal/portal-choices";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";

export function useTableSort(columns: readonly string[]): {
  order: RowOrder | undefined;
  onOrder: (order: RowOrder | undefined) => void;
} {
  const { personId } = useViewer();
  const path = usePagePath();
  const sort = usePortalSearch().sort;
  const setSearch = useSetPortalSearch();

  return {
    order: orderFromSort(sort, columns),
    onOrder: (next) => {
      const value = sortFromOrder(next, columns);
      setSearch({ sort: value }, { replace: true });
      rememberChoice(personId, "sort", value, pageKey(path));
    },
  };
}
