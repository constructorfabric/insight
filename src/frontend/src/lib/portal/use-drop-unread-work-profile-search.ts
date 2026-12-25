import { useEffect } from "react";

import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";

export function useDropUnreadWorkProfileSearch(): void {
  const search = usePortalSearch();
  const setSearch = useSetPortalSearch();
  useEffect(() => {
    if (search.scope == null && search.direct == null && search.focus == null && search.team == null) {
      return;
    }
    setSearch(
      { scope: undefined, direct: undefined, focus: undefined, team: undefined },
      { replace: true },
    );
  }, [search.scope, search.direct, search.focus, search.team, setSearch]);
}
