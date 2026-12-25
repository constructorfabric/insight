import { useEffect } from "react";
import { Navigate } from "@tanstack/react-router";

import { NoAccessPage } from "@/components/portal/no-access-page";
import { PeopleView } from "@/components/portal/people-view";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { useViewer } from "@/auth";
import { linkTo } from "@/lib/portal/portal-routes";
import { rememberChoice } from "@/lib/portal/portal-choices";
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
  const access = usePersonAccess(person ?? personId ?? "");
  const shownTeam = person ?? personId;

  useEffect(() => {
    if (!shownTeam || access === "deny" || access === "wait") return;
    rememberChoice(personId, "team", shownTeam);
  }, [shownTeam, access, personId]);

  if (policyPending) return <CenteredSpinner className="min-h-40" />;

  if (isFlat && person) {
    return <Navigate {...linkTo({ zone: "people", item: item ?? "roster" })} search replace />;
  }
  if (!isFlat && !person && personId) {
    return (
      <Navigate
        {...linkTo({ zone: "people", person: personId, item: item ?? "roster" })}
        search
        replace
      />
    );
  }

  if (!isFlat && person) {
    if (access === "wait") return <CenteredSpinner className="min-h-40" />;
    if (access === "deny") return <NoAccessPage />;
  }

  return <PeopleView person={person ?? personId ?? ""} item={item} />;
}
