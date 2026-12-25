import { createFileRoute, redirect } from "@tanstack/react-router";

import { PeopleView } from "@/components/portal/people-view";
import { getViewerPersonId } from "@/auth";
import { teamViewItem } from "@/lib/portal/nav-model";
import { hrefOf, legacyRedirect } from "@/lib/portal/legacy-paths";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import { teamItem } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";

export const Route = createFileRoute("/_shell/people/$person/team/$view")({
  validateSearch: validateMetricsViewSearch,
  beforeLoad: ({ params, search, location }) => {
    if (params.view === "score") {
      const next = legacyRedirect(location.pathname, search as Record<string, unknown>, {
        personId: getViewerPersonId() ?? params.person,
        hasReports: true,
      });
      if (next) {
        throw redirect({ href: hrefOf(next.pathname, next.search), replace: true });
      }
    }
    if (!teamItem(params.view)) {
      throw redirect({ to: "/people/$person/team", params: { person: params.person }, replace: true });
    }
  },
  staticData: { zone: "people" },
  component: TeamView,
});

function TeamView() {
  const { person, view } = Route.useParams();
  const showPlanned = usePortalShowPlanned();
  return <PeopleView person={person} item={teamViewItem(teamItem(view) ?? null, showPlanned)} />;
}
