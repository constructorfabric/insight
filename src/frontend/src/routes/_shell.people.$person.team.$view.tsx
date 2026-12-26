import { createFileRoute, redirect } from "@tanstack/react-router";

import { LegacyTeamError } from "@/components/portal/legacy-team-error";
import { TeamPage } from "@/components/portal/team-page";
import { redirectLegacyTeam } from "@/lib/portal/legacy-team-route";
import { teamViewItem } from "@/lib/portal/nav-model";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import { teamItem } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";

export const Route = createFileRoute("/_shell/people/$person/team/$view")({
  validateSearch: validateMetricsViewSearch,
  beforeLoad: async ({ params, search, location }) => {
    await redirectLegacyTeam(location.pathname, search as Record<string, unknown>);
    if (!teamItem(params.view)) {
      throw redirect({
        to: "/people/$person/team",
        params: { person: params.person },
        search: true,
        replace: true,
      });
    }
  },
  errorComponent: LegacyTeamError,
  staticData: { zone: "people" },
  component: TeamView,
});

function TeamView() {
  const { person, view } = Route.useParams();
  const showPlanned = usePortalShowPlanned();
  return <TeamPage person={person} item={teamViewItem(teamItem(view) ?? null, showPlanned)} />;
}
