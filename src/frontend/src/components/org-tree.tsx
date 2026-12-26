import { Link, useParams } from "@tanstack/react-router";
import { ChevronDown, ChevronRight, User, Users } from "lucide-react";
import { useMemo, useState } from "react";

import type { PeopleListItem } from "@/api/identity-client";
import { useViewer } from "@/auth";
import {
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from "@gears-frontx/ui-kit";
import { personName } from "@/lib/identities/person-display";
import { rememberChoice } from "@/lib/portal/portal-choices";
import { linkTo } from "@/lib/portal/portal-routes";
import {
  filterOrgTree,
  type OrgTreeFilter,
} from "@/lib/portal/org-tree-filter";
import { rosterTree } from "@/lib/insight/identity-tree";
import { useVisibilityPolicy } from "@/queries/identity-me";
import { useVisibleRoster } from "@/queries/visible-roster";
import type { IdentityPerson } from "@/types/insight";

const UNNAMED_PERSON = "Unnamed person";

function personIdEq(a: string, b: string): boolean {
  return a.toLowerCase() === b.toLowerCase();
}

function containsPerson(node: IdentityPerson, personId: string): boolean {
  if (personIdEq(node.person_id, personId)) return true;
  return node.subordinates.some((s) => containsPerson(s, personId));
}

function PersonNode({
  node,
  depth,
  activePersonId,
  leadsToTeam,
  viewerPersonId,
  filter,
  expansionOverrides,
  onExpandedChange,
}: {
  node: IdentityPerson;
  depth: number;
  activePersonId: string | null;
  leadsToTeam: boolean;
  viewerPersonId: string | null;
  filter: OrgTreeFilter | null;
  expansionOverrides: ReadonlyMap<string, boolean>;
  onExpandedChange: (personId: string, expanded: boolean) => void;
}) {
  if (filter && !filter.visible.has(node.person_id)) return null;
  const hasReports = node.subordinates.length > 0;
  const isActive = activePersonId
    ? personIdEq(activePersonId, node.person_id)
    : false;
  const hasActiveDescendant =
    hasReports && activePersonId
      ? node.subordinates.some((s) => containsPerson(s, activePersonId))
      : false;
  const defaultOpen = depth === 0 || isActive || hasActiveDescendant;
  const open = filter
    ? true
    : (expansionOverrides.get(node.person_id) ?? defaultOpen);
  const label = personName(node) ?? UNNAMED_PERSON;
  const link =
    hasReports && leadsToTeam ? (
      <Link {...linkTo({ zone: "people", person: node.person_id, item: "roster" })} />
    ) : (
      <Link {...linkTo({ zone: "person", person: node.person_id })} />
    );
  return (
    <>
      <SidebarMenuItem>
        <div
          className="flex min-w-0 items-center gap-1"
          style={{ paddingLeft: `${0.5 + depth * 0.875}rem` }}
        >
          {hasReports ? (
            filter ? (
              <span
                aria-hidden
                className="flex size-8 shrink-0 items-center justify-center text-muted-foreground [&>svg]:size-4"
              >
                <ChevronDown />
              </span>
            ) : (
              <SidebarMenuButton
                type="button"
                aria-expanded={open}
                aria-label={`${open ? "Collapse" : "Expand"} ${label}`}
                className="w-8 shrink-0 justify-center"
                onClick={() => onExpandedChange(node.person_id, !open)}
              >
                {open ? <ChevronDown /> : <ChevronRight />}
              </SidebarMenuButton>
            )
          ) : (
            <span aria-hidden className="size-8 shrink-0" />
          )}
          <SidebarMenuButton
            isActive={isActive}
            render={link}
            className="min-w-0 flex-1"
            onClick={() => {
              if (hasReports && leadsToTeam) rememberChoice(viewerPersonId, "team", node.person_id);
            }}
          >
            {hasReports ? <Users /> : <User />}
            <span className="truncate">{label}</span>
          </SidebarMenuButton>
        </div>
      </SidebarMenuItem>
      {hasReports && open
        ? node.subordinates.map((sub) => (
            <PersonNode
              key={sub.person_id}
              node={sub}
              depth={depth + 1}
              activePersonId={activePersonId}
              leadsToTeam={leadsToTeam}
              viewerPersonId={viewerPersonId}
              filter={filter}
              expansionOverrides={expansionOverrides}
              onExpandedChange={onExpandedChange}
            />
          ))
        : null}
    </>
  );
}

function RosterList({
  query,
  roster,
}: {
  query: string;
  roster: readonly PeopleListItem[];
}) {
  const activePersonId = useRoutePerson();

  const listed = useMemo(() => {
    const term = query.trim().toLowerCase();
    const rows = roster
      .map((person) => ({
        person,
        label: personName(person) ?? UNNAMED_PERSON,
      }))
      .sort((left, right) => left.label.localeCompare(right.label));
    return term
      ? rows.filter((row) => row.label.toLowerCase().includes(term))
      : rows;
  }, [roster, query]);

  if (!listed.length) {
    return (
      <p className="px-4 py-2 text-sm text-muted-foreground">
        No one here matches “{query.trim()}”
      </p>
    );
  }

  return (
    <SidebarMenu>
      {listed.map(({ person, label }) => (
        <SidebarMenuItem key={person.person_id}>
          <SidebarMenuButton
            isActive={
              activePersonId
                ? personIdEq(activePersonId, person.person_id)
                : false
            }
            render={
              <Link
                to="/people/$person"
                params={{ person: person.person_id }}
              />
            }
          >
            <span className="w-4 shrink-0" />
            <User />
            <span className="truncate">{label}</span>
          </SidebarMenuButton>
        </SidebarMenuItem>
      ))}
    </SidebarMenu>
  );
}

export function OrgTree({
  leadsToTeam = false,
  query = "",
}: { leadsToTeam?: boolean; query?: string } = {}) {
  const { isFlat } = useVisibilityPolicy();
  const { personId: viewerPersonId } = useViewer();
  const { roster } = useVisibleRoster(true);
  const viewer = useMemo(
    () => (viewerPersonId ? rosterTree(roster, viewerPersonId) : null),
    [roster, viewerPersonId]
  );
  const activePersonId = useRoutePerson();
  const filter = useMemo(() => filterOrgTree(viewer, query), [viewer, query]);
  const [expansionOverrides, setExpansionOverrides] = useState<
    ReadonlyMap<string, boolean>
  >(() => new Map());

  const setExpanded = (personId: string, expanded: boolean) => {
    setExpansionOverrides((current) => {
      const next = new Map(current);
      next.set(personId, expanded);
      return next;
    });
  };

  if (isFlat) return <RosterList query={query} roster={roster} />;
  if (!viewer) return null;
  if (filter && filter.visible.size === 0) {
    return (
      <p className="px-4 py-2 text-sm text-muted-foreground">
        No one here matches “{query.trim()}”
      </p>
    );
  }

  return (
    <SidebarMenu>
      <PersonNode
        node={viewer}
        depth={0}
        activePersonId={activePersonId}
        leadsToTeam={leadsToTeam}
        viewerPersonId={viewerPersonId}
        filter={filter}
        expansionOverrides={expansionOverrides}
        onExpandedChange={setExpanded}
      />
    </SidebarMenu>
  );
}

function useRoutePerson(): string | null {
  const { person } = useParams({ strict: false }) as { person?: string };
  return person ?? null;
}
