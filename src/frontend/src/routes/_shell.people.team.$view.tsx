import { createFileRoute, redirect } from "@tanstack/react-router";

import { TeamPage } from "@/components/portal/team-page";
import { teamViewItem } from "@/lib/portal/nav-model";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import { teamItem } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";

export const Route = createFileRoute("/_shell/people/team/$view")({
  validateSearch: validateMetricsViewSearch,
  beforeLoad: ({ params }) => {
    if (!teamItem(params.view) || params.view === "score") {
      throw redirect({ to: "/people/team", search: true, replace: true });
    }
  },
  staticData: { zone: "people" },
  component: FlatTeamView,
});

function FlatTeamView() {
  const { view } = Route.useParams();
  const showPlanned = usePortalShowPlanned();
  return <TeamPage item={teamViewItem(teamItem(view) ?? null, showPlanned)} />;
}
