import { Navigate } from "@tanstack/react-router";

import { LoadError } from "@/components/portal/load-error";
import { NoAccessPage } from "@/components/portal/no-access-page";
import { ScoringScreen } from "@/components/portal/scoring-screen";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { useViewer } from "@/auth";
import { itemHidden, itemPlanned } from "@/lib/portal/nav-policy";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { useViewerIsManager } from "@/lib/portal/use-viewer-is-manager";
import { useVisibleRoster } from "@/queries/visible-roster";

export function WorkProfilesPage() {
  const { personId } = useViewer();
  const { isManager, isPending, isError } = useViewerIsManager();
  const roster = useVisibleRoster(true);
  const showPlanned = usePortalShowPlanned();

  if (itemHidden("people", "scoring") || (itemPlanned("people", "scoring") && !showPlanned)) {
    return <NoAccessPage />;
  }
  if (isError) return <LoadError onRetry={roster.retry} />;
  if (isPending) return <CenteredSpinner className="min-h-40" />;
  if (!isManager && personId) {
    return (
      <Navigate {...linkTo({ zone: "people", person: personId, item: "scoring" })} search replace />
    );
  }
  return <ScoringScreen />;
}
