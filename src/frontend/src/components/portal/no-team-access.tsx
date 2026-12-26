import { Navigate, useRouterState } from "@tanstack/react-router";

import { NoAccessPage } from "@/components/portal/no-access-page";
import { useViewer } from "@/auth";
import { searchForOtherTeam } from "@/lib/portal/portal-page-search";
import { linkTo } from "@/lib/portal/portal-routes";
import { useNavLocation } from "@/lib/portal/use-nav-location";

export function NoTeamAccess() {
  const { personId } = useViewer();
  const { zone, item } = useNavLocation();
  const fromMenu = useRouterState({ select: (state) => state.location.state.fromMenu });

  if (!fromMenu || !personId) return <NoAccessPage />;

  const target =
    zone === "people"
      ? linkTo({ zone, person: personId, item: item ?? "roster" })
      : { to: "." as const };
  return (
    <Navigate
      {...target}
      search={(prev: object) => ({ ...searchForOtherTeam(prev), scope: undefined })}
      state
      replace
    />
  );
}
