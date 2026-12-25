import { useEffect } from "react";
import { Navigate } from "@tanstack/react-router";

import { ScoringScreen } from "@/components/portal/scoring-view";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { useViewer } from "@/auth";
import { itemHidden, itemPlanned } from "@/lib/portal/nav-policy";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { useViewerReach } from "@/lib/portal/use-viewer-reach";

export function WorkProfilesPage() {
  const { personId } = useViewer();
  const { canSeeOthers, isPending } = useViewerReach();
  const showPlanned = usePortalShowPlanned();
  useDropUnreadWorkProfileSearch();

  if (itemHidden("people", "scoring") || (itemPlanned("people", "scoring") && !showPlanned)) {
    return <Navigate {...linkTo({ zone: "overview" })} replace />;
  }
  if (isPending) return <CenteredSpinner className="min-h-40" />;
  if (!canSeeOthers && personId) {
    return <Navigate {...linkTo({ zone: "people", person: personId, item: "scoring" })} replace />;
  }
  return <ScoringScreen />;
}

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
