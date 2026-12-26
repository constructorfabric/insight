import { useState } from "react";

import { useViewer } from "@/auth";
import { pageKey, rememberChoice, usePagePath } from "@/lib/portal/portal-choices";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { formatSortParam, parseSortParam } from "@/lib/portal/sort-param";

export type SortKey = "name" | "issues" | string;
export type SortDirection = "ascending" | "descending";

export type SortState =
  | { key: null }
  | { key: SortKey; direction: SortDirection };

export interface GridSort {
  sort: SortState;
  toggleSort: (key: SortKey, firstDirection?: SortDirection) => void;
}

export function useLocalSort(): GridSort {
  const [sort, setSort] = useState<SortState>({ key: null });
  return {
    sort,
    toggleSort: (key, firstDirection = "ascending") =>
      setSort((current) => nextSort(current, key, firstDirection)),
  };
}

export function useUrlSort(): GridSort {
  const { personId } = useViewer();
  const path = usePagePath();
  const sort = sortFromParam(usePortalSearch().sort);
  const setSearch = useSetPortalSearch();
  return {
    sort,
    toggleSort: (key, firstDirection = "ascending") => {
      const value = sortToParam(nextSort(sort, key, firstDirection));
      void setSearch({ sort: value }, { replace: true });
      rememberChoice(personId, "sort", value, pageKey(path));
    },
  };
}

function sortFromParam(raw: string | undefined): SortState {
  const sort = parseSortParam(raw);
  return sort
    ? { key: sort.key, direction: sort.descending ? "descending" : "ascending" }
    : { key: null };
}

function sortToParam(sort: SortState): string | undefined {
  if (sort.key == null) return undefined;
  return formatSortParam({ key: sort.key, descending: sort.direction === "descending" });
}

function nextSort(
  current: SortState,
  key: SortKey,
  firstDirection: SortDirection,
): SortState {
  if (current.key !== key) return { key, direction: firstDirection };
  if (current.direction === firstDirection) {
    return {
      key,
      direction: firstDirection === "ascending" ? "descending" : "ascending",
    };
  }
  return { key: null };
}
