import { createFileRoute, redirect } from "@tanstack/react-router";

import { getViewerPersonId } from "@/auth";
import { bareLandingZone } from "@/lib/portal/landing-zone";
import { getPortalShowPlanned } from "@/lib/portal/portal-store";
import { storedSearchForPath } from "@/lib/portal/portal-choices";
import { knownChoicesFromCache } from "@/lib/portal/known-choices";
import { visiblePersonIds } from "@/lib/portal/legacy-viewer";
import { queryClient } from "@/query-client";
import { definedSearch } from "@/lib/portal/portal-page-search";
import { filledPath, linkTo } from "@/lib/portal/portal-routes";
import { validateGlobalSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/")({
  validateSearch: validateGlobalSearch,
  beforeLoad: async ({ search }) => {
    const person = getViewerPersonId();
    const visible = person ? await visiblePersonIds() : undefined;
    const zone = bareLandingZone(getPortalShowPlanned());
    const target = zone === "overview" ? { zone } : person ? { zone, person } : null;
    if (!target) {
      throw redirect({
        to: "/dashboards",
        search: {
          ...storedSearchForPath(
            "/dashboards",
            person,
            visible,
            knownChoicesFromCache(queryClient),
          ),
          ...definedSearch(search),
        },
      });
    }
    const path = filledPath(target);
    throw redirect({
      ...linkTo(target),
      search: {
        ...storedSearchForPath(path, person, visible, knownChoicesFromCache(queryClient)),
        ...definedSearch(search),
      },
    });
  },
});
