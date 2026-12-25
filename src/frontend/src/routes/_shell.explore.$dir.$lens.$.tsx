import { createFileRoute, redirect } from "@tanstack/react-router";

import { DirectionView } from "@/components/portal/direction-view";
import { hrefOf, legacyRedirect } from "@/lib/portal/legacy-paths";
import { validateExploreSearch } from "@/lib/portal/portal-search";
import { directionLens } from "@/lib/portal/portal-routes";
import { getViewerPersonId } from "@/auth";

export const Route = createFileRoute("/_shell/explore/$dir/$lens/$")({
  validateSearch: validateExploreSearch,
  beforeLoad: ({ params, search, location }) => {
    if (!directionLens(params.dir, params.lens)) {
      throw redirect({ to: "/explore/$dir", params: { dir: params.dir }, search: true, replace: true });
    }
    const next = legacyRedirect(location.pathname, search as Record<string, unknown>, {
      personId: getViewerPersonId() ?? "",
      hasReports: true,
    });
    if (next) throw redirect({ href: hrefOf(next.pathname, next.search), replace: true });
  },
  staticData: { zone: "directions" },
  component: LensRepoView,
});

function LensRepoView() {
  const { dir, lens } = Route.useParams();
  return <DirectionView dir={dir} lens={directionLens(dir, lens)?.lens ?? ""} />;
}
