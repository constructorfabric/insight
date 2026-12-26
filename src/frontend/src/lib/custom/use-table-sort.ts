import { useViewer } from "@/auth";
import { pageKey, rememberChoice, usePagePath } from "@/lib/portal/portal-choices";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";

export function useTableSort(): {
  sort: string | undefined;
  onSort: (sort: string | undefined) => void;
} {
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
