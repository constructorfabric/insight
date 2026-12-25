import { createFileRoute, redirect } from "@tanstack/react-router";

import { getViewerPersonId } from "@/auth";
import { PortalLayout } from "@/components/portal/portal-layout";
import { hrefOf } from "@/lib/portal/legacy-paths";
import { definedSearch, searchKeptOnPath } from "@/lib/portal/portal-page-search";
import { validatePortalSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell")({
  validateSearch: validatePortalSearch,
  beforeLoad: ({ location, search }) => {
    const kept = searchKeptOnPath(
      location.pathname,
      search as Record<string, unknown>,
      getViewerPersonId(),
    );
    const current = hrefOf(location.pathname, definedSearch(search as Record<string, unknown>));
    const next = hrefOf(location.pathname, kept);
    if (current !== next) throw redirect({ href: next, replace: true });
  },
  component: PortalLayout,
});
