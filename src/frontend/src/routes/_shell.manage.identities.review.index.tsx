import { createFileRoute, redirect } from "@tanstack/react-router";

import { validateIdentitiesSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/manage/identities/review/")({
  validateSearch: validateIdentitiesSearch,
  beforeLoad: ({ search }) => {
    throw redirect({ to: "/manage/identities", search, replace: true });
  },
});
