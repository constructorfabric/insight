import { pageKey, usePagePath } from "@/lib/portal/portal-choices";
import { usePortalSearch, type DashboardListSearch } from "@/lib/portal/portal-search";

export function useDashboardListSearch(): (
  patch: DashboardListSearch,
) => DashboardListSearch & { q?: string } {
  const onList = pageKey(usePagePath()) === "dashboards";
  const { q, owned, tag } = usePortalSearch();
  return (patch) => (onList ? { q, owned, tag, ...patch } : patch);
}
