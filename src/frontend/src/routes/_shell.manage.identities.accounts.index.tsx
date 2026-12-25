import { createFileRoute, redirect } from "@tanstack/react-router";

import { validateIdentitiesSearch } from "@/lib/portal/portal-search";

export const Route = createFileRoute("/_shell/manage/identities/accounts/")({
  validateSearch: validateIdentitiesSearch,
  beforeLoad: ({ search }) => {
    throw redirect({ to: "/manage/identities/$mode", params: { mode: "find" }, search, replace: true });
  },
});
