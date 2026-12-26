import { createFileRoute, redirect } from "@tanstack/react-router";

import { DEFAULT_SCOPE, parseScope } from "@/lib/portal/identity-scopes";
import { redirectLegacyThing } from "@/lib/portal/legacy-route";

export const Route = createFileRoute("/_shell/manage/identities/$mode")({
  beforeLoad: ({ params, search, location }) => {
    redirectLegacyThing({ pathname: location.pathname, search });
    const scope = parseScope(params.mode);
    if (scope === undefined || scope === DEFAULT_SCOPE) {
      throw redirect({ to: "/manage/identities", search, replace: true });
    }
    if (scope !== params.mode) {
      throw redirect({ to: "/manage/identities/$mode", params: { mode: scope }, search, replace: true });
    }
  },
});
