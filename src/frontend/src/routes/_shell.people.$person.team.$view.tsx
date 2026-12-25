import { createFileRoute, redirect } from "@tanstack/react-router";

import { TeamPage } from "@/components/portal/team-page";
import { getViewerPersonId } from "@/auth";
import { teamLegacyHref } from "@/lib/portal/legacy-paths";
import { teamViewItem } from "@/lib/portal/nav-model";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import { teamItem } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";

export const Route = createFileRoute("/_shell/people/$person/team/$view")({
  validateSearch: validateMetricsViewSearch,
  beforeLoad: ({ params, search, location }) => {
    const href = teamLegacyHref(location.pathname, search as Record<string, unknown>, {
      personId: getViewerPersonId() ?? params.person,
      hasReports: true,
    });
    if (href) throw redirect({ href, replace: true });
    if (!teamItem(params.view)) {
      throw redirect({
        to: "/people/$person/team",
        params: { person: params.person },
        search: true,
        replace: true,
      });
    }
  },
  staticData: { zone: "people" },
  component: TeamView,
});

function TeamView() {
  const { person, view } = Route.useParams();
  const showPlanned = usePortalShowPlanned();
  return <TeamPage person={person} item={teamViewItem(teamItem(view) ?? null, showPlanned)} />;
}
