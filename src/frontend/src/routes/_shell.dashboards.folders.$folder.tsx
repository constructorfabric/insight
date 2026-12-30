import { createFileRoute } from "@tanstack/react-router";

import { DashboardsIndex } from "@/components/custom/dashboards-index";
import { validateDashboardListSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/dashboards/folders/$folder")({
  validateSearch: validateDashboardListSearch,
  staticData: { zone: "custom" },
  component: DashboardsIndex,
});
