import { createFileRoute, redirect } from "@tanstack/react-router";

import { getViewerPersonId } from "@/auth";
import { PortalLayout } from "@/components/portal/portal-layout";
import { hrefOf } from "@/lib/portal/legacy-paths";
import { definedSearch, sameSearch, searchKeptOnPath } from "@/lib/portal/portal-page-search";
import { validatePortalSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell")({
  validateSearch: validatePortalSearch,
  beforeLoad: ({ location, search }) => {
    const kept = searchKeptOnPath(
      location.pathname,
      search as Record<string, unknown>,
      getViewerPersonId(),
    );
    if (!sameSearch(definedSearch(search as Record<string, unknown>), kept)) {
      throw redirect({ href: hrefOf(location.pathname, kept), replace: true });
    }
  },
  component: PortalLayout,
});
