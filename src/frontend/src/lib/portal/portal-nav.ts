import { useQueryClient } from "@tanstack/react-query";
import { useNavigate, useRouterState } from "@tanstack/react-router";
import { useCallback, useMemo } from "react";

import { useViewer } from "@/auth";
import { normalizePersonId } from "@/lib/metrics/entity";
import { type OrgScope, usePortalShowPlanned } from "@/lib/portal/portal-store";
import {
  pageKey,
  rememberChoice,
  storedPeopleTeam,
  storedSearchForPath,
} from "@/lib/portal/portal-choices";
import { knownChoicesFromCache } from "@/lib/portal/known-choices";
import { searchKeptOnPath, teamPersonOnPath } from "@/lib/portal/portal-page-search";
import { filledPath, linkTo, type NavTarget } from "@/lib/portal/portal-routes";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useVisibilityPolicy } from "@/queries/identity-me";
import {
  settledVisibleIds,
  useVisibleRoster,
  type VisibleRoster,
} from "@/queries/visible-roster";
import { recordUsageEvent, scopeLabel } from "@/telemetry";

function visibleIds(roster: VisibleRoster): ReadonlySet<string> | undefined {
  if (roster.isPending || roster.isError) return undefined;
  return new Set(roster.roster.map((person) => normalizePersonId(person.person_id)));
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
  opts?: { replace?: boolean; stored?: boolean },
) => void {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const { personId } = useViewer();
  const current = usePortalSearch();
  const roster = useVisibleRoster(true);
  const visible = useMemo(() => visibleIds(roster), [roster]);
  return useCallback(
    (target, opts) => {
      void (async () => {
        const seen =
          opts?.stored && visible === undefined
            ? await settledVisibleIds(queryClient)
            : visible;
        const path = filledPath(target);
        const search = opts?.stored
          ? storedSearchForPath(path, personId, seen, knownChoicesFromCache(queryClient))
          : searchKeptOnPath(path, current as Record<string, unknown>, personId);
        void navigate({ ...linkTo(target), search, replace: opts?.replace ?? false });
      })();
    },
    [navigate, personId, current, visible, queryClient],
  );
}

export interface PortalNavActions {
  setItem: (item: string | null) => void;
  openItem: (zone: "overview" | "aicost" | "reports" | "manage", item: string) => void;
  setAcct: (acct: string | null) => void;
  openDirection: (dir: string, lens?: string) => void;
  openRepository: (repo: string) => void;
  setSlice: (slice: string) => void;
  setScope: (patch: Partial<OrgScope>) => void;
}

export function usePortalNavActions(): PortalNavActions {
  const setSearch = useSetPortalSearch();
  const go = useGo();
  const { zone, person, dir, lens } = useNavLocation();
  const { isFlat } = useVisibilityPolicy();
  const { personId } = useViewer();
  const pathname = useRouterState({ select: (state) => state.location.pathname });
  const current = usePortalSearch();
  const queryClient = useQueryClient();
  const roster = useVisibleRoster(true);
  const visible = useMemo(() => visibleIds(roster), [roster]);
  return useMemo(
    () => ({
      setItem: (item) => {
        const picked = item ?? undefined;
        void (async () => {
          const seen =
            visible === undefined ? await settledVisibleIds(queryClient) : visible;
          const team =
            teamPersonOnPath(pathname) ?? storedPeopleTeam(personId, seen) ?? personId ?? person;
          if (zone === "person") go({ zone, person, section: picked }, { stored: true });
          else if (zone === "people") {
            if (picked === "scoring") {
              go({ zone: "people", item: "scoring" }, { stored: true });
              return;
            }
            if (isFlat) go({ zone, item: picked }, { stored: true });
            else if (team) go({ zone, person: team, item: picked }, { stored: true });
          }
          else if (zone === "overview" || zone === "aicost" || zone === "reports" || zone === "manage") {
            go({ zone, item: picked }, { stored: true });
          }
        })();
      },
      openItem: (target, item) => go({ zone: target, item }, { stored: true }),
      setAcct: (acct) => {
        if (acct) go({ zone: "manage", item: "identities", account: acct });
        else go({ zone: "manage", item: "identities" });
      },
      openDirection: (dir, lens) => go({ zone: "directions", dir: dir || undefined, lens }),
      openRepository: (repo) => {
        if (repo) go({ zone: "directions", dir, lens, repo });
        else go({ zone: "directions", dir, lens });
      },
      setSlice: (slice) => {
        recordUsageEvent("cohort", slice || "none");
        rememberChoice(personId, "slice", slice || undefined);
        setSearch({ slice: slice || undefined });
      },
      setScope: (patch) => {
        recordUsageEvent(
          "scope",
          scopeLabel({
            root: patch.root ?? null,
            directOnly: patch.directOnly ?? false,
            attrFilter: patch.attrFilter,
          }),
        );
        const ownTeam =
          "root" in patch &&
          normalizePersonId(patch.root ?? "") === normalizePersonId(personId ?? "");
        if ("root" in patch && patch.root) rememberChoice(personId, "team", patch.root);
        if ("directOnly" in patch) {
          rememberChoice(
            personId,
            "direct",
            patch.directOnly ? "true" : undefined,
            pageKey(pathname),
          );
        } else if (
          "root" in patch &&
          normalizePersonId(patch.root ?? "") !== normalizePersonId(current.scope ?? "")
        ) {
          rememberChoice(personId, "direct", undefined, pageKey(pathname));
        }
        return setSearch((prev) => ({
          ...("root" in patch ? { scope: ownTeam ? undefined : (patch.root ?? undefined) } : {}),
          ...("directOnly" in patch ? { direct: patch.directOnly } : {}),
          ...("root" in patch &&
          !("directOnly" in patch) &&
          normalizePersonId(patch.root ?? "") !== normalizePersonId(prev.scope ?? "")
            ? { direct: undefined }
            : {}),
        }));
      },
    }),
    [setSearch, go, zone, person, dir, lens, isFlat, personId, pathname, current.scope, visible, queryClient],
  );
}
