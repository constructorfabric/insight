import { createFileRoute } from "@tanstack/react-router";

import { WorkProfilesPage } from "@/components/portal/work-profiles-page";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/people/work-profiles")({
  validateSearch: validateMetricsViewSearch,
  staticData: { zone: "people", item: "scoring" },
  component: WorkProfilesPage,
});
