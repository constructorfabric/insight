import { usePortalSearch } from "@/lib/portal/portal-search";
import { useSetPageChoice } from "@/lib/portal/use-set-page-choice";

export interface TableSort {
  sort: string | undefined;
  onSort: (sort: string | undefined) => void;
}

export function useTableSort(): TableSort {
  const { sort } = usePortalSearch();
  const setPageChoice = useSetPageChoice();

  return { sort, onSort: (next) => setPageChoice({ sort: next }) };
}
