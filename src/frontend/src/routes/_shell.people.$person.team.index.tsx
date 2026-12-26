import { createFileRoute } from "@tanstack/react-router";

import { LegacyTeamError } from "@/components/portal/legacy-team-error";
import { TeamPage } from "@/components/portal/team-page";
import { redirectLegacyTeam } from "@/lib/portal/legacy-team-route";
import { teamViewItem } from "@/lib/portal/nav-model";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";

export const Route = createFileRoute("/_shell/people/$person/team/")({
  validateSearch: validateMetricsViewSearch,
  beforeLoad: async ({ location, search }) => {
    await redirectLegacyTeam(location.pathname, search as Record<string, unknown>);
  },
  errorComponent: LegacyTeamError,
  staticData: { zone: "people" },
  component: TeamIndex,
});

function TeamIndex() {
  const { person } = Route.useParams();
  const showPlanned = usePortalShowPlanned();
  return <TeamPage person={person} item={teamViewItem("roster", showPlanned)} />;
}
