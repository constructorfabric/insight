import { createFileRoute, redirect } from "@tanstack/react-router";

import { TeamPage } from "@/components/portal/team-page";
import { teamLegacyHref, type LegacyViewer } from "@/lib/portal/legacy-paths";
import { legacyViewer } from "@/lib/portal/legacy-viewer";
import { teamViewItem } from "@/lib/portal/nav-model";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import { teamItem } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";

export const Route = createFileRoute("/_shell/people/$person/team/$view")({
  validateSearch: validateMetricsViewSearch,
  beforeLoad: async ({ params, search, location }) => {
    let viewer: LegacyViewer;
    try {
      viewer = await legacyViewer();
    } catch {
      return;
    }
    const href = teamLegacyHref(
      location.pathname,
      search as Record<string, unknown>,
      viewer,
    );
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
