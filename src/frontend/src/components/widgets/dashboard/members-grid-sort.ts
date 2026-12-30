import { useState } from "react";

import { usePortalSearch } from "@/lib/portal/portal-search";
import { formatSortParam, parseSortParam } from "@/lib/portal/sort-param";
import { useSetPageChoice } from "@/lib/portal/use-set-page-choice";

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

export function useUrlSort(metricKeys: readonly string[]): GridSort {
  const sort = sortFromParam(usePortalSearch().sort, metricKeys);
  const setPageChoice = useSetPageChoice();
  return {
    sort,
    toggleSort: (key, firstDirection = "ascending") =>
      setPageChoice({ sort: sortToParam(nextSort(sort, key, firstDirection)) }),
  };
}

function sortFromParam(raw: string | undefined, metricKeys: readonly string[]): SortState {
  const sort = parseSortParam(raw);
  if (!sort || !["name", "issues", ...metricKeys].includes(sort.key)) return { key: null };
  return { key: sort.key, direction: sort.descending ? "descending" : "ascending" };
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
