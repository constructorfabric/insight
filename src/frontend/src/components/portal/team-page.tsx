import { useEffect } from "react";
import { Navigate } from "@tanstack/react-router";

import { NoAccessPage } from "@/components/portal/no-access-page";
import { PeopleView } from "@/components/portal/people-view";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { useViewer } from "@/auth";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { usePersonAccess } from "@/lib/portal/use-person-access";
import { useVisibilityPolicy } from "@/queries/identity-me";

export function TeamPage({
  person,
  item,
}: {
  person?: string;
  item: string | null;
}) {
  const { personId } = useViewer();
  const { isFlat, isPending: policyPending } = useVisibilityPolicy();
  const search = usePortalSearch();
  const setSearch = useSetPortalSearch();
  const access = usePersonAccess(person ?? personId ?? "");

  useEffect(() => {
    if (search.scope == null && search.focus == null && search.team == null) return;
    setSearch({ scope: undefined, focus: undefined, team: undefined }, { replace: true });
  }, [search.scope, search.focus, search.team, setSearch]);

  if (policyPending) return <CenteredSpinner className="min-h-40" />;

  if (isFlat && person) {
    return <Navigate {...linkTo({ zone: "people", item: item ?? "roster" })} replace />;
  }
  if (!isFlat && !person && personId) {
    return (
      <Navigate {...linkTo({ zone: "people", person: personId, item: item ?? "roster" })} replace />
    );
  }

  if (!isFlat && person) {
    if (access === "wait") return <CenteredSpinner className="min-h-40" />;
    if (access === "deny") return <NoAccessPage />;
  }

  return <PeopleView person={person ?? personId ?? ""} item={item} />;
}
