import { useQueryClient } from "@tanstack/react-query";
import { useNavigate, useRouterState } from "@tanstack/react-router";
import { useCallback, useMemo } from "react";

import { useViewer } from "@/auth";
import { flattenSubordinates, rosterTree } from "@/lib/insight/identity-tree";
import { normalizePersonId } from "@/lib/metrics/entity";
import { type OrgScope, usePortalShowPlanned } from "@/lib/portal/portal-store";
import {
  forgetStoredTeam,
  peopleTeamOf,
  rememberChoice,
  storedSearchForPath,
} from "@/lib/portal/portal-choices";
import { knownChoicesFromCache } from "@/lib/portal/known-choices";
import {
  searchKeptOnPath,
  searchOverStored,
  teamPersonOnPath,
} from "@/lib/portal/portal-page-search";
import { filledPath, linkTo, type NavTarget } from "@/lib/portal/portal-routes";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useVisibilityPolicy } from "@/queries/identity-me";
import { useVisibleRoster, type VisibleRoster } from "@/queries/visible-roster";
import { recordUsageEvent, scopeLabel } from "@/telemetry";

function visibleIds(roster: VisibleRoster): ReadonlySet<string> | undefined {
  if (roster.isPending || roster.isError) return undefined;
  return new Set(roster.roster.map((person) => normalizePersonId(person.person_id)));
}

function peopleOnPath(path: string, roster: VisibleRoster): ReadonlySet<string> | undefined {
  const team = teamPersonOnPath(path);
  if (!team || roster.isPending || roster.isError) return visibleIds(roster);
  const pivot = rosterTree(roster.roster, team);
  if (!pivot) return new Set();
  return new Set(
    [pivot, ...flattenSubordinates(pivot)].map((person) => normalizePersonId(person.person_id)),
  );
}

export function usePortalSlice(): string {
  const slice = usePortalSearch().slice ?? "";
  return usePortalShowPlanned() ? slice : "";
}

export function usePortalScope(): OrgScope {
  const { scope, direct } = usePortalSearch();
  return useMemo(
    () => ({ root: scope ?? null, directOnly: direct ?? false }),
    [scope, direct],
  );
}

export function useGo(): (
  target: NavTarget,
  opts?: { stored?: true | "under-url" },
) => void {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const { personId } = useViewer();
  const current = usePortalSearch();
  const roster = useVisibleRoster(true);
  return useCallback(
    (target, opts) => {
      const path = filledPath(target);
      const kept = searchKeptOnPath(path, current as Record<string, unknown>, personId);
      if (!opts?.stored) {
        void navigate({ ...linkTo(target), search: kept });
        return;
      }
      const stored = storedSearchForPath(path, personId, visibleIds(roster), {
        ...knownChoicesFromCache(queryClient),
        people: peopleOnPath(path, roster),
      });
      void navigate({
        ...linkTo(target),
        search: opts.stored === "under-url" ? searchOverStored(stored, kept) : stored,
        state: { fromMenu: true },
      });
    },
    [navigate, personId, current, roster, queryClient],
  );
}

export function usePickTeam(): (team: string | null) => void {
  const { personId } = useViewer();
  return useCallback(
    (team) => {
      recordUsageEvent("scope", scopeLabel({ root: team, directOnly: false }));
      if (team) rememberChoice(personId, "team", team);
      else forgetStoredTeam(personId);
    },
    [personId],
  );
}

export interface PortalNavActions {
  setItem: (item: string | null) => void;
  openItem: (zone: "overview" | "aicost" | "reports" | "manage", item: string) => void;
  openDirection: (dir: string, lens?: string) => void;
  openRepository: (repo: string) => void;
  setSlice: (slice: string) => void;
  setDirectOnly: (directOnly: boolean) => void;
}

export function usePortalNavActions(): PortalNavActions {
  const setSearch = useSetPortalSearch();
  const go = useGo();
  const { zone, person, dir, lens } = useNavLocation();
  const { isFlat } = useVisibilityPolicy();
  const { personId } = useViewer();
  const pathname = useRouterState({ select: (state) => state.location.pathname });
  const roster = useVisibleRoster(true);

  return useMemo(() => {
    const own = personId ?? person;
    const peopleTeam = () => peopleTeamOf(pathname, personId, visibleIds(roster), own);

    return {
      setItem: (item) => {
        const picked = item ?? undefined;
        if (zone === "person") go({ zone, person, section: picked }, { stored: true });
        else if (zone === "people") {
          if (picked === "scoring") {
            go({ zone: "people", item: "scoring" }, { stored: true });
            return;
          }
          const team = peopleTeam();
          if (isFlat) go({ zone, item: picked }, { stored: true });
          else if (team) go({ zone, person: team, item: picked }, { stored: true });
        }
        else if (zone === "overview" || zone === "aicost" || zone === "reports" || zone === "manage") {
          go({ zone, item: picked }, { stored: true });
        }
      },
      openItem: (target, item) => go({ zone: target, item }, { stored: true }),
      openDirection: (dir, lens) =>
        go({ zone: "directions", dir: dir || undefined, lens }, { stored: "under-url" }),
      openRepository: (repo) => {
        if (repo) go({ zone: "directions", dir, lens, repo });
        else go({ zone: "directions", dir, lens });
      },
      setSlice: (slice) => {
        recordUsageEvent("cohort", slice || "none");
        rememberChoice(personId, "slice", slice || undefined);
        void setSearch({ slice: slice || undefined });
      },
      setDirectOnly: (directOnly) => {
        const team = peopleTeam();
        recordUsageEvent("scope", scopeLabel({ root: team, directOnly }));
        rememberChoice(personId, "direct", directOnly ? normalizePersonId(team) : undefined);
        void setSearch({ direct: directOnly });
      },
    };
  }, [setSearch, go, zone, person, dir, lens, isFlat, personId, pathname, roster]);
}
