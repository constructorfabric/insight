import { createFileRoute, redirect } from "@tanstack/react-router";

import { ManageView } from "@/components/portal/manage-view";
import { getViewerPersonId } from "@/auth";
import { hrefOf, legacyRedirect } from "@/lib/portal/legacy-paths";
import { validateIdentitiesSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/manage/identities/")({
  validateSearch: validateIdentitiesSearch,
  beforeLoad: ({ search, location }) => {
    const next = legacyRedirect(location.pathname, search as Record<string, unknown>, {
      personId: getViewerPersonId() ?? "",
      hasReports: true,
    });
    if (next) throw redirect({ href: hrefOf(next.pathname, next.search), replace: true });
  },
  staticData: { zone: "manage", item: "identities" },
  component: () => <ManageView item="identities" />,
});
