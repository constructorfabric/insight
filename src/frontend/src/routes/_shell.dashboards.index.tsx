import { createFileRoute } from "@tanstack/react-router";

import { DashboardsIndex } from "@/components/custom/dashboards-index";
import { redirectLegacyThing } from "@/lib/portal/legacy-route";
import { validateDashboardListSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/dashboards/")({
  validateSearch: validateDashboardListSearch,
  beforeLoad: ({ search, location }) => {
    redirectLegacyThing({ pathname: location.pathname, search });
  },
  component: DashboardsIndex,
});
