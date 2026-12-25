import { Navigate } from "@tanstack/react-router";

import { NoAccessPage } from "@/components/portal/no-access-page";
import { ScoringScreen } from "@/components/portal/scoring-view";
import { useDropUnreadWorkProfileSearch } from "@/lib/portal/use-drop-unread-work-profile-search";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { itemHidden, itemPlanned } from "@/lib/portal/nav-policy";
import { linkTo } from "@/lib/portal/portal-routes";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { usePersonAccess } from "@/lib/portal/use-person-access";

export function WorkProfilePage({ person }: { person: string }) {
  const showPlanned = usePortalShowPlanned();
  const access = usePersonAccess(person);
  useDropUnreadWorkProfileSearch();

  if (itemHidden("people", "scoring") || (itemPlanned("people", "scoring") && !showPlanned)) {
    return <Navigate {...linkTo({ zone: "overview" })} replace />;
  }
  if (access === "wait") return <CenteredSpinner className="min-h-40" />;
  if (access === "deny") return <NoAccessPage />;
  return <ScoringScreen person={person} />;
}
