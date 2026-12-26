import { createFileRoute } from "@tanstack/react-router";

import { ManageView } from "@/components/portal/manage-view";
import { redirectLegacyThing } from "@/lib/portal/legacy-route";
import { validateIdentitiesSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/manage/identities/")({
  validateSearch: validateIdentitiesSearch,
  beforeLoad: ({ search, location }) => {
    redirectLegacyThing({ pathname: location.pathname, search });
  },
  staticData: { zone: "manage", item: "identities" },
  component: () => <ManageView item="identities" />,
});
