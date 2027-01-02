import { createFileRoute } from "@tanstack/react-router";

import { DirectionView } from "@/components/portal/direction-view";
import { validateExploreSearch } from "@/lib/portal/portal-search";
import { directionLens } from "@/lib/portal/portal-routes";

export const Route = createFileRoute("/_shell/explore/$dir/$lens/$")({
  validateSearch: validateExploreSearch,
  staticData: { zone: "directions" },
  component: LensRepoView,
});

function LensRepoView() {
  const { dir, lens } = Route.useParams();
  return <DirectionView dir={dir} lens={directionLens(dir, lens)?.lens ?? ""} />;
}
