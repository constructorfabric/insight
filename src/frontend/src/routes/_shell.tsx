import { createFileRoute, redirect } from "@tanstack/react-router";

import { getViewerPersonId } from "@/auth";
import { PortalLayout } from "@/components/portal/portal-layout";
import { hrefOf, legacyScopeTarget } from "@/lib/portal/legacy-paths";
import { definedSearch, sameSearch, searchKeptOnPath } from "@/lib/portal/portal-page-search";
import { validatePortalSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell")({
  validateSearch: validatePortalSearch,
  beforeLoad: ({ location, search: parsed }) => {
    const search = parsed as Record<string, unknown>;
    const viewerId = getViewerPersonId();

    const scoped = legacyScopeTarget(location.pathname, search, viewerId);
    if (scoped) throw redirect({ href: hrefOf(scoped.pathname, scoped.search), replace: true });

    const kept = searchKeptOnPath(location.pathname, search, viewerId);
    if (!sameSearch(definedSearch(search), kept)) {
      throw redirect({ href: hrefOf(location.pathname, kept), replace: true });
    }
  },
  component: PortalLayout,
});
