import { useNavigate } from "@tanstack/react-router";
import { useCallback, useMemo } from "react";

import { useViewer } from "@/auth";
import { normalizePersonId } from "@/lib/metrics/entity";
import { type OrgScope, usePortalShowPlanned } from "@/lib/portal/portal-store";
import { rememberChoice, storedSearchForPath } from "@/lib/portal/portal-choices";
import { filledPath, linkTo, type NavTarget } from "@/lib/portal/portal-routes";
import { usePortalSearch, useSetPortalSearch } from "@/lib/portal/portal-search";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useVisibilityPolicy } from "@/queries/identity-me";
import { recordUsageEvent, scopeLabel } from "@/telemetry";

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
  const { personId } = useViewer();
  return useCallback(
    (target, opts) => {
      const search = opts?.stored ? storedSearchForPath(filledPath(target), personId) : undefined;
      void navigate({ ...linkTo(target), search, replace: opts?.replace ?? false });
    },
    [navigate, personId],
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

  return useMemo(
    () => ({
      setItem: (item) => {
        const picked = item ?? undefined;
        if (zone === "person") go({ zone, person, section: picked }, { stored: true });
        else if (zone === "people") {
          if (picked === "scoring") {
            go({ zone: "people", item: "scoring" }, { stored: true });
            return;
          }
          if (isFlat) go({ zone, item: picked }, { stored: true });
          else if (person) go({ zone, person, item: picked }, { stored: true });
        }
        else if (zone === "overview" || zone === "aicost" || zone === "reports" || zone === "manage") {
          go({ zone, item: picked }, { stored: true });
        }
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
    [setSearch, go, zone, person, dir, lens, isFlat, personId],
  );
}
