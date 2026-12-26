import { createFileRoute } from "@tanstack/react-router";

import { WorkProfilePage } from "@/components/portal/work-profile-page";
import { validateMetricsViewSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/people/$person/work-profile")({
  validateSearch: validateMetricsViewSearch,
  staticData: { zone: "people", item: "scoring" },
  component: ProfilePage,
});

function ProfilePage() {
  const { person } = Route.useParams();
  return <WorkProfilePage person={person} />;
}
