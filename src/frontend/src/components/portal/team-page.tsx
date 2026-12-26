import { Navigate } from "@tanstack/react-router";

import { LoadError } from "@/components/portal/load-error";
import { NoAccessPage } from "@/components/portal/no-access-page";
import { PeopleView } from "@/components/portal/people-view";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { useViewer } from "@/auth";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePersonAccess } from "@/lib/portal/use-person-access";
import { useVisibilityPolicy } from "@/queries/identity-me";
import { useVisibleRoster } from "@/queries/visible-roster";

export function TeamPage({
  person,
  item,
}: {
  person?: string;
  item: string | null;
}) {
  const { personId } = useViewer();
  const { isFlat, isPending: policyPending, isError: policyError, retry: retryPolicy } =
    useVisibilityPolicy();
  const access = usePersonAccess(person ?? personId ?? "");
  const roster = useVisibleRoster(true);
  if (policyPending) return <CenteredSpinner className="min-h-40" />;
  if (policyError) return <LoadError onRetry={retryPolicy} />;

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
    if (access === "error") return <LoadError onRetry={roster.retry} />;
    if (access === "deny") return <NoAccessPage />;
  }

  return <PeopleView item={item} />;
}
