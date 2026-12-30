import { createFileRoute, redirect } from "@tanstack/react-router";

import { TeamPage } from "@/components/portal/team-page";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import { teamItem } from "@/lib/portal/portal-routes";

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
  return <TeamPage item={teamItem(view) ?? "roster"} />;
}
