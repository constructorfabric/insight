import { createFileRoute, redirect } from "@tanstack/react-router";

import { ManageView } from "@/components/portal/manage-view";
import { getViewerPersonId } from "@/auth";
import { DEFAULT_SCOPE, parseScope } from "@/lib/portal/identity-scopes";
import { hrefOf, legacyRedirect } from "@/lib/portal/legacy-paths";
import { validateIdentitiesSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/manage/identities/$mode")({
  validateSearch: validateIdentitiesSearch,
  beforeLoad: ({ params, search, location }) => {
    const next = legacyRedirect(location.pathname, search as Record<string, unknown>, {
      personId: getViewerPersonId() ?? "",
      hasReports: true,
    });
    if (next) throw redirect({ href: hrefOf(next.pathname, next.search), replace: true });
    const scope = parseScope(params.mode);
    if (scope === undefined || scope === DEFAULT_SCOPE) {
      throw redirect({ to: "/manage/identities", search, replace: true });
    }
    if (scope !== params.mode) {
      throw redirect({ to: "/manage/identities/$mode", params: { mode: scope }, search, replace: true });
    }
  },
  staticData: { zone: "manage", item: "identities" },
  component: IdentitiesPage,
});

function IdentitiesPage() {
  const { mode } = Route.useParams();
  return <ManageView item="identities" mode={mode} />;
}
