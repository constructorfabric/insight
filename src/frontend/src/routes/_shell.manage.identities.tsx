import { createFileRoute, useRouterState } from "@tanstack/react-router";

import { ManageView } from "@/components/portal/manage-view";
import { validateIdentitiesSearch } from "@/lib/portal/portal-search";
import { identitiesSubject } from "@/lib/portal/thing-on-path";

export const Route = createFileRoute("/_shell/manage/identities")({
  validateSearch: validateIdentitiesSearch,
  staticData: { zone: "manage", item: "identities" },
  component: IdentitiesPage,
});

function IdentitiesPage() {
  const mode = useRouterState({
    select: (state) => identitiesSubject(state.matches.at(-1)?.pathname ?? "").mode,
  });
  return <ManageView item="identities" mode={mode} />;
}
