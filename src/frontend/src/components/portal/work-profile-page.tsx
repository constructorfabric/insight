import { Navigate } from "@tanstack/react-router";

import { LoadError } from "@/components/portal/load-error";
import { NoAccessPage } from "@/components/portal/no-access-page";
import { ScoringScreen } from "@/components/portal/scoring-screen";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { itemHidden, itemPlanned } from "@/lib/portal/nav-policy";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { usePersonAccess } from "@/lib/portal/use-person-access";
import { useVisibleRoster } from "@/queries/visible-roster";

export function WorkProfilePage({ person }: { person: string }) {
  const showPlanned = usePortalShowPlanned();
  const access = usePersonAccess(person);

  const roster = useVisibleRoster(true);
  if (itemHidden("people", "scoring") || (itemPlanned("people", "scoring") && !showPlanned)) {
    return <Navigate {...linkTo({ zone: "overview" })} search replace />;
  }
  if (access === "wait") return <CenteredSpinner className="min-h-40" />;
  if (access === "error") return <LoadError onRetry={roster.retry} />;
  if (access === "deny") return <NoAccessPage />;
  return <ScoringScreen person={person} />;
}
