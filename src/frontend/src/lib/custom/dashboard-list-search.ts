import { useViewer } from "@/auth";
import { pageKey, storedSearchForPath, usePagePath } from "@/lib/portal/portal-choices";
import { usePortalSearch, type DashboardListSearch } from "@/lib/portal/portal-search";

type ListSearch = DashboardListSearch & { q?: string };

export function useDashboardListSearch(): ListSearch {
  const { personId } = useViewer();
  const onList = pageKey(usePagePath()) === "dashboards";
  const { q, owned, tag } = usePortalSearch();
  return onList ? { q, owned, tag } : storedSearchForPath("/dashboards", personId);
}
