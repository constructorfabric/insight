import { createFileRoute } from "@tanstack/react-router";

import { TeamPage } from "@/components/portal/team-page";
import { teamViewItem } from "@/lib/portal/nav-model";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";

export const Route = createFileRoute("/_shell/people/team/")({
  validateSearch: validateMetricsViewSearch,
  staticData: { zone: "people" },
  component: FlatTeamIndex,
});

function FlatTeamIndex() {
  const showPlanned = usePortalShowPlanned();
  return <TeamPage item={teamViewItem("roster", showPlanned)} />;
}
