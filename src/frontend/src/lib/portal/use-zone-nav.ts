import { useQueryClient } from "@tanstack/react-query";
import { useRouterState } from "@tanstack/react-router";

import { useViewer } from "@/auth";
import { normalizePersonId } from "@/lib/metrics/entity";
import { zoneHidden } from "@/lib/portal/nav-policy";
import {
  ZONES,
  ZONES_FOR_EVERYONE,
  zoneIsPlanned,
  type Zone,
} from "@/lib/portal/nav-model";
import { useGo } from "@/lib/portal/portal-nav";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { storedPeopleTeam } from "@/lib/portal/portal-choices";
import { teamPersonOnPath } from "@/lib/portal/portal-page-search";
import { useViewerReach } from "@/lib/portal/use-viewer-reach";
import { useIsAdmin, useVisibilityPolicy } from "@/queries/identity-me";
import { settledVisibleIds, useVisibleRoster } from "@/queries/visible-roster";

export interface ZoneNav {
  zones: Zone[];
  activeZone: string;
  me: string;
  selectZone: (zone: Zone, item?: string) => void;
}

export function useZoneNav(): ZoneNav {
  const go = useGo();
  const { zone: activeZone, person: activePerson } = useNavLocation();
  const pathname = useRouterState({ select: (state) => state.location.pathname });
  const { personId: viewerPersonId } = useViewer();
  const me = viewerPersonId ?? activePerson;
  const { canSeeOthers, isPending: reachPending } = useViewerReach();
  const showPlanned = usePortalShowPlanned();
  const orgZonesVisible = canSeeOthers || reachPending;
  const { isAdmin } = useIsAdmin();
  const { isFlat } = useVisibilityPolicy();
  const queryClient = useQueryClient();
  const visibleRoster = useVisibleRoster(true);
  const visible =
    visibleRoster.isPending || visibleRoster.isError
      ? undefined
      : new Set(visibleRoster.roster.map((person) => normalizePersonId(person.person_id)));
  const teamOnPath = teamPersonOnPath(pathname);

  const zones = ZONES.filter((z) => {
    if (zoneHidden(z.id) || (zoneIsPlanned(z) && !showPlanned)) return false;
    // INVARIANT: every signed-in viewer keeps the people zone so Metrics view stays reachable.
    if (ZONES_FOR_EVERYONE.has(z.id) || z.id === "people") return true;

    return orgZonesVisible || (z.id === "manage" && isAdmin);
  });

  function selectZone(zone: Zone, item?: string) {
    void (async () => {
      const seen = visible === undefined ? await settledVisibleIds(queryClient) : visible;
      const team = teamOnPath ?? storedPeopleTeam(viewerPersonId, seen) ?? me;
      switch (zone.id) {
        case "person":
          if (me) go({ zone: "person", person: me, section: item }, { stored: true });
          return;
        case "people":
          if (item === "scoring") {
            if (canSeeOthers) go({ zone: "people", item: "scoring" }, { stored: true });
            else if (me) go({ zone: "people", person: me, item: "scoring" }, { stored: true });
            return;
          }
          if (isFlat) go({ zone: "people", item }, { stored: true });
          else if (team) go({ zone: "people", person: team, item }, { stored: true });
          return;
        case "directions":
          go({ zone: "directions" }, { stored: true });
          return;
        case "custom":
          go({ zone: "custom" }, { stored: true });
          return;
        case "overview":
        case "aicost":
        case "reports":
        case "manage":
          go({ zone: zone.id, item }, { stored: true });
      }
    })();
  }

  return { zones, activeZone, me, selectZone };
}
