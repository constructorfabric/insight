import { useViewer } from "@/auth";
import { pageKey, rememberChoice, usePagePath } from "@/lib/portal/portal-choices";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";

export interface TableSort {
  sort: string | undefined;
  onSort: (sort: string | undefined) => void;
}

export function useTableSort(): TableSort {
  const { personId } = useViewer();
  const path = usePagePath();
  const { sort } = usePortalSearch();
  const setSearch = useSetPortalSearch();

  return {
    sort,
    onSort: (next) => {
      setSearch({ sort: next }, { replace: true });
      rememberChoice(personId, "sort", next, pageKey(path));
    },
  };
}
