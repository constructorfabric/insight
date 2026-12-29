import { Navigate } from "@tanstack/react-router";

import { LoadError } from "@/components/portal/load-error";
import { NoTeamAccess } from "@/components/portal/no-team-access";
import { PeopleView } from "@/components/portal/people-view";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { useViewer } from "@/auth";
import { normalizePersonId } from "@/lib/metrics/entity";
import { teamViewItem } from "@/lib/portal/nav-model";
import { searchForOtherTable } from "@/lib/portal/portal-page-search";
import { filledPath, linkTo, type NavTarget } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { usePersonAccess } from "@/lib/portal/use-person-access";
import { useVisibilityPolicy } from "@/queries/identity-me";
import { useVisibleRoster } from "@/queries/visible-roster";

export function TeamPage({
  person,
  item,
}: {
  person?: string;
  item: string;
}) {
  const { personId } = useViewer();
  const { isFlat, isPending: policyPending, isError: policyError, retry: retryPolicy } =
    useVisibilityPolicy();
  const access = usePersonAccess(person ?? personId ?? "");
  const roster = useVisibleRoster(true);
  const view = teamViewItem(item, usePortalShowPlanned());

  if (policyPending) return <CenteredSpinner className="min-h-40" />;
  if (policyError) return <LoadError onRetry={retryPolicy} />;

  if (!isFlat) {
    if (access === "wait") return <CenteredSpinner className="min-h-40" />;
    if (access === "error") return <LoadError onRetry={roster.retry} />;
    if (access === "deny") return <NoTeamAccess />;
  }

  const team = isFlat ? undefined : (person ?? personId ?? undefined);
  const ownTeam = !team || normalizePersonId(team) === normalizePersonId(personId ?? "");
  const target: NavTarget = {
    zone: "people",
    person: view === "scoring" && ownTeam ? undefined : team,
    item: view,
  };
  if (filledPath(target) !== filledPath({ zone: "people", person, item })) {
    return <Navigate {...linkTo(target)} search={view === item ? true : searchForOtherTable} replace />;
  }

  return <PeopleView item={view} />;
}
