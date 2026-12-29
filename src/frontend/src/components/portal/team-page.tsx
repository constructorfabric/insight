import { Navigate } from "@tanstack/react-router";

import { LoadError } from "@/components/portal/load-error";
import { NoTeamAccess } from "@/components/portal/no-team-access";
import { PeopleView } from "@/components/portal/people-view";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { useViewer } from "@/auth";
import { teamViewItem } from "@/lib/portal/nav-model";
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

  const target: NavTarget =
    view === "scoring"
      ? { zone: "people", item: view }
      : { zone: "people", person: isFlat ? undefined : (person ?? personId ?? undefined), item: view ?? item };
  if (filledPath(target) !== filledPath({ zone: "people", person, item })) {
    return <Navigate {...linkTo(target)} search replace />;
  }

  if (!isFlat && person) {
    if (access === "wait") return <CenteredSpinner className="min-h-40" />;
    if (access === "error") return <LoadError onRetry={roster.retry} />;
    if (access === "deny") return <NoTeamAccess />;
  }

  return <PeopleView item={view} />;
}
