import { createFileRoute, redirect } from "@tanstack/react-router";

import { TeamPage } from "@/components/portal/team-page";
import { teamLegacyHref, type LegacyViewer } from "@/lib/portal/legacy-paths";
import { legacyViewer } from "@/lib/portal/legacy-viewer";
import { teamViewItem } from "@/lib/portal/nav-model";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";

export const Route = createFileRoute("/_shell/people/$person/team/")({
  validateSearch: validateMetricsViewSearch,
  beforeLoad: async ({ location, search }) => {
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
  },
  staticData: { zone: "people" },
  component: TeamIndex,
});

function TeamIndex() {
  const { person } = Route.useParams();
  const showPlanned = usePortalShowPlanned();
  return <TeamPage person={person} item={teamViewItem("roster", showPlanned)} />;
}
