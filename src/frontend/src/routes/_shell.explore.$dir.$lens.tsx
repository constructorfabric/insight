import { Outlet, createFileRoute, redirect } from "@tanstack/react-router";

import { redirectLegacyThing } from "@/lib/portal/legacy-route";
import { validateExploreSearch } from "@/lib/portal/portal-search";
import { directionLens } from "@/lib/portal/portal-routes";

export const Route = createFileRoute("/_shell/explore/$dir/$lens")({
  validateSearch: validateExploreSearch,
  beforeLoad: ({ params, search, location }) => {
    if (!directionLens(params.dir, params.lens)) {
      throw redirect({ to: "/explore/$dir", params: { dir: params.dir }, search: true, replace: true });
    }
    redirectLegacyThing({ pathname: location.pathname, search });
  },
  staticData: { zone: "directions" },
  component: Outlet,
});
