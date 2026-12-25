import { createFileRoute, redirect } from "@tanstack/react-router";

import { DashboardsIndex } from "@/components/custom/dashboards-index";
import { getViewerPersonId } from "@/auth";
import { hrefOf, legacyRedirect } from "@/lib/portal/legacy-paths";
import { validateDashboardListSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/dashboards/")({
  validateSearch: validateDashboardListSearch,
  beforeLoad: ({ search, location }) => {
    const next = legacyRedirect(location.pathname, search as Record<string, unknown>, {
      personId: getViewerPersonId() ?? "",
      hasReports: true,
    });
    if (next) throw redirect({ href: hrefOf(next.pathname, next.search), replace: true });
  },
  component: DashboardsIndex,
});
