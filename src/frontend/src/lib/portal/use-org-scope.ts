import { useMemo } from "react";

import { useViewer } from "@/auth";
import {
  findIdentityNode,
  flattenSubordinates,
  hasIndirectReports,
  rosterTree,
  scopeRosterToDirectReports,
  type RosterEntry,
} from "@/lib/insight/identity-tree";
import { usePortalScope } from "@/lib/portal/portal-nav";
import type { OrgScope } from "@/lib/portal/portal-store";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import type { PeopleListItem } from "@/api/identity-client";
import { personDisplayName } from "@/lib/identities/person-display";
import { useVisibilityPolicy } from "@/queries/identity-me";
import { useVisibleRoster } from "@/queries/visible-roster";
import type { IdentityPerson, TeamMember } from "@/types/insight";

export interface ManagerNode {
  person_id: string;
  name: string;
  depth: number;
  subtreeMemberCount: number;
  directMemberCount: number;
}

export interface ResolvedScope {
  pivot: IdentityPerson | null;
  roster: RosterEntry[] | null;
  members: TeamMember[];
  label: string;
  managerNodes: ManagerNode[];
  canDirectOnly: boolean;
}

export const WHOLE_ORG_LABEL = "Whole organisation";

function teamMember(person: IdentityPerson | RosterEntry): TeamMember {
  return { person_id: person.person_id, name: personDisplayName(person) };
}

export function flatOrgScope(
  roster: readonly PeopleListItem[] | null,
): ResolvedScope {
  if (!roster) {
    return {
      pivot: null,
      roster: null,
      members: [],
      label: WHOLE_ORG_LABEL,
      managerNodes: [],
      canDirectOnly: false,
    };
  }

  const entries: RosterEntry[] = roster.map((person) => ({
    person_id: person.person_id,
    email: person.email ?? "",
    display_name: person.display_name ?? "",
    username: person.username ?? "",
    supervisor_person_id: null,
    is_direct: false,
  }));

  return {
    pivot: null,
    roster: entries,
    members: entries.map(teamMember),
    label: WHOLE_ORG_LABEL,
    managerNodes: [],
    canDirectOnly: false,
  };
}

export function resolveScopeRoster(
  tree: IdentityPerson | null,
  viewerPersonId: string | null,
  scope: OrgScope,
): ResolvedScope {
  if (!tree) {
    return {
      pivot: null,
      roster: null,
      members: [],
      label: "",
      managerNodes: [],
      canDirectOnly: false,
    };
  }
  const viewerNode =
    (viewerPersonId ? findIdentityNode(tree, viewerPersonId) : null) ?? tree;
  const pivot =
    (scope.root ? findIdentityNode(viewerNode, scope.root) : null) ?? viewerNode;
  const full = flattenSubordinates(pivot);
  const canDirectOnly = hasIndirectReports(full);
  const roster = scopeRosterToDirectReports(full, canDirectOnly && scope.directOnly);

  const managerNodes: ManagerNode[] = [];
  const walk = (node: IdentityPerson, depth: number): number => {
    const entry =
      node.subordinates.length > 0
        ? {
            person_id: node.person_id,
            name: personDisplayName(node),
            depth,
            subtreeMemberCount: 0,
            directMemberCount: node.subordinates.length + 1,
          }
        : null;
    if (entry) managerNodes.push(entry);
    let memberCount = 1;
    for (const sub of node.subordinates) memberCount += walk(sub, depth + 1);
    if (entry) entry.subtreeMemberCount = memberCount;
    return memberCount;
  };
  walk(viewerNode, 0);

  return {
    pivot,
    roster,
    members: [pivot, ...(roster ?? [])].map(teamMember),
    label: personDisplayName(pivot),
    managerNodes,
    canDirectOnly,
  };
}

export function useOrgScope(): ResolvedScope & {
  isLoading: boolean;
  isError: boolean;
  refetch: () => void;
  pivotPersonId: string;
} {
  const { personId } = useViewer();
  const portalScope = usePortalScope();
  const location = useNavLocation();
  const { isFlat } = useVisibilityPolicy();
  const onTeamPage = location.zone === "people" && location.item !== "scoring";
  const teamRoot = isFlat ? null : location.person || personId;
  const scope = useMemo<OrgScope>(
    () =>
      onTeamPage
        ? { root: teamRoot, directOnly: portalScope.directOnly }
        : portalScope,
    [onTeamPage, teamRoot, portalScope],
  );
  const visibleRoster = useVisibleRoster(true);
  const tree = useMemo(
    () =>
      visibleRoster.isPending || !personId
        ? null
        : rosterTree(visibleRoster.roster, personId),
    [visibleRoster.isPending, visibleRoster.roster, personId],
  );

  const resolved = useMemo(() => {
    if (isFlat) {
      const roster = visibleRoster.isPending ? null : visibleRoster.roster;
      if (
        roster &&
        scope.root &&
        !roster.some((person) => person.person_id === scope.root)
      ) {
        return {
          pivot: null,
          roster: null,
          members: [],
          label: "",
          managerNodes: [],
          canDirectOnly: false,
        };
      }
      return flatOrgScope(roster);
    }
    if (tree && scope.root && !findIdentityNode(tree, scope.root)) {
      return {
        pivot: null,
        roster: null,
        members: [],
        label: "",
        managerNodes: [],
        canDirectOnly: false,
      };
    }
    return resolveScopeRoster(tree, personId, scope);
  }, [
    isFlat,
    visibleRoster.isPending,
    visibleRoster.roster,
    tree,
    personId,
    scope,
  ]);

  return {
    ...resolved,
    isLoading: visibleRoster.isPending,
    isError: visibleRoster.isError,
    refetch: visibleRoster.retry,
    pivotPersonId: resolved.pivot?.person_id ?? personId ?? "",
  };
}
