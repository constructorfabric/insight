import { Navigate } from "@tanstack/react-router";

import { LoadError } from "@/components/portal/load-error";
import { ScoringScreen } from "@/components/portal/scoring-view";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { useViewer } from "@/auth";
import { itemHidden, itemPlanned } from "@/lib/portal/nav-policy";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { useViewerReach } from "@/lib/portal/use-viewer-reach";
import { useVisibilityPolicy } from "@/queries/identity-me";
import { useVisibleRoster } from "@/queries/visible-roster";

export function WorkProfilesPage() {
  const { personId } = useViewer();
  const { canSeeOthers, isPending, isError } = useViewerReach();
  const roster = useVisibleRoster(true);
  const policy = useVisibilityPolicy();
  const showPlanned = usePortalShowPlanned();

  if (itemHidden("people", "scoring") || (itemPlanned("people", "scoring") && !showPlanned)) {
    return <Navigate {...linkTo({ zone: "overview" })} search replace />;
  }
  if (isError) {
    return (
      <LoadError
        onRetry={() => {
          roster.retry();
          policy.retry();
        }}
      />
    );
  }
  if (isPending) return <CenteredSpinner className="min-h-40" />;
  if (!canSeeOthers && personId) {
    return (
      <Navigate {...linkTo({ zone: "people", person: personId, item: "scoring" })} search replace />
    );
  }
  return <ScoringScreen />;
}
