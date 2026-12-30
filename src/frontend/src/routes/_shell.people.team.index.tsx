import { createFileRoute } from "@tanstack/react-router";

import { TeamPage } from "@/components/portal/team-page";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/people/team/")({
  validateSearch: validateMetricsViewSearch,
  staticData: { zone: "people" },
  component: FlatTeamIndex,
});

function FlatTeamIndex() {
  return <TeamPage item="roster" />;
}
