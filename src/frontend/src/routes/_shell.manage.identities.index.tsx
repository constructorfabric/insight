import { createFileRoute } from "@tanstack/react-router";

import { redirectLegacyThing } from "@/lib/portal/legacy-route";

export const Route = createFileRoute("/_shell/manage/identities/")({
  beforeLoad: ({ search, location }) => {
    redirectLegacyThing({ pathname: location.pathname, search });
  },
});
