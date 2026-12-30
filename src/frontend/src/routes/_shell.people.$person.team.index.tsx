import { createFileRoute } from "@tanstack/react-router";

import { TeamPage } from "@/components/portal/team-page";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/people/$person/team/")({
  validateSearch: validateMetricsViewSearch,
  staticData: { zone: "people" },
  component: TeamIndex,
});

function TeamIndex() {
  const { person } = Route.useParams();
  return <TeamPage person={person} item="roster" />;
}
