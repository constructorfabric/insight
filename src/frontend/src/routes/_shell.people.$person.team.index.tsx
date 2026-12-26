import { createFileRoute } from "@tanstack/react-router";

import { TeamPage } from "@/components/portal/team-page";
import { teamViewItem } from "@/lib/portal/nav-model";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";

export const Route = createFileRoute("/_shell/people/$person/team/")({
  validateSearch: validateMetricsViewSearch,
  staticData: { zone: "people" },
  component: TeamIndex,
});

function TeamIndex() {
  const { person } = Route.useParams();
  const showPlanned = usePortalShowPlanned();
  return <TeamPage person={person} item={teamViewItem("roster", showPlanned)} />;
}
