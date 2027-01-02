import { Layers, LayoutGrid, Search, User } from "lucide-react";
import type { TFunction } from "i18next";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { OrgTree } from "@/components/org-tree";
import { ItemButton } from "@/components/portal/pane-nav";
import {
  Input,
  ScrollArea,
  SidebarGroup,
  SidebarGroupContent,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from "@gears-frontx/ui-kit";
import { PaneGroupLabel } from "@/components/portal/pane-group-label";
import { resolveText } from "@/i18n/localized-text";
import { visibleGroups } from "@/lib/insight/groups";
import {
  orderByReadiness,
  peopleItemsFor,
  isMetricsViewItem,
  teamViewItem,
  zoneIsPlanned,
} from "@/lib/portal/nav-model";
import { navPolicy, personSectionPlanned } from "@/lib/portal/nav-policy";
import { usePortalNavActions } from "@/lib/portal/portal-nav";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useDismissDrawer } from "@/lib/portal/use-dismiss-drawer";
import { usePersonAccess } from "@/lib/portal/use-person-access";
import { useViewerReach } from "@/lib/portal/use-viewer-reach";
import type { ZoneNav } from "@/lib/portal/use-zone-nav";
import {
  usePersonSectionStandings,
  useSelectedPersonSection,
  type SectionStanding,
} from "@/lib/portal/use-person-sections";
import { STATUS_BG_CLASS } from "@/lib/status";
import { cn } from "@/lib/utils";
import { useVisibilityPolicy } from "@/queries/identity-me";

export function PeopleNav({ nav }: { nav: ZoneNav }) {
  const showPlanned = usePortalShowPlanned();
  const view = teamViewItem(useNavLocation().item, showPlanned);
  return (
    <>
      <PeopleViews nav={nav} />
      {nav.activeZone === "person" ? <PersonSectionsNav /> : null}
      {nav.activeZone === "people" && !isMetricsViewItem(view) && view !== "scoring" ? <WorkChart /> : null}
    </>
  );
}

function PeopleViews({ nav }: { nav: ZoneNav }) {
  const { t } = useTranslation();
  const { zones, activeZone, me, selectZone } = nav;
  const { setItem } = usePortalNavActions();
  const dismiss = useDismissDrawer();
  const { person: activePerson, item: picked } = useNavLocation();
  const { isFlat } = useVisibilityPolicy();
  const reach = useViewerReach();
  const showPlanned = usePortalShowPlanned();
  const item = teamViewItem(picked, showPlanned);
  const personZone = zones.find((zone) => zone.id === "person");
  const peopleZone = zones.find((zone) => zone.id === "people");
  // INVARIANT: cohort views stay while reach is pending. They hide when the viewer cannot see other people.
  const cohortViews = reach.canSeeOthers || reach.isPending;
  const teamViews = peopleZone
    ? orderByReadiness(
        peopleItemsFor(isFlat, navPolicy(), {
          canSeeOthers: cohortViews,
          hasReports: reach.isManager || reach.isPending,
        }),
        showPlanned,
      )
    : [];

  return (
    <SidebarGroup>
      <PaneGroupLabel>{t("nav.groups.views")}</PaneGroupLabel>
      <SidebarGroupContent>
        <SidebarMenu>
          {personZone ? (
            <SidebarMenuItem>
              <SidebarMenuButton
                data-planned={zoneIsPlanned(personZone) || undefined}
                isActive={activeZone === "person" && activePerson === me}
                onClick={() => {
                  selectZone(personZone);
                  dismiss();
                }}
              >
                <User />
                <span>{t("nav.items.me")}</span>
              </SidebarMenuButton>
            </SidebarMenuItem>
          ) : null}
          {peopleZone
            ? teamViews.map((view) => (
                <ItemButton
                  key={view.id}
                  item={view}
                  active={
                    activeZone === "people" &&
                    (item === view.id || (view.id === "metrics" && isMetricsViewItem(item)))
                  }
                  onPick={() =>
                    activeZone === "people"
                      ? setItem(view.id)
                      : selectZone(peopleZone, view.id)
                  }
                />
              ))
            : null}
        </SidebarMenu>
      </SidebarGroupContent>
    </SidebarGroup>
  );
}

function WorkChart() {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const { isFlat } = useVisibilityPolicy();

  const find = (
    <div className="px-2">
      <Input
        type="search"
        icon={<Search />}
        value={query}
        onChange={(event) => setQuery(event.target.value)}
        placeholder={t("nav.find_someone")}
        aria-label={t("nav.find_someone_org")}
      />
    </div>
  );

  // WORKAROUND: Search stays outside ScrollArea because inertial scrolling can
  // draw its scrollbar and rows over the search.
  return (
    <SidebarGroup className="min-h-0 flex-1">
      {isFlat ? null : <PaneGroupLabel>{t("nav.groups.workchart")}</PaneGroupLabel>}
      <SidebarGroupContent className="flex min-h-0 flex-1 flex-col gap-2">
        {find}
        <ScrollArea data-slot="scroll-area" className="min-h-0 flex-1">
          <OrgTree leadsToTeam query={query} />
        </ScrollArea>
      </SidebarGroupContent>
    </SidebarGroup>
  );
}

function sectionCue(
  standing: SectionStanding | undefined,
  t: TFunction
): { title: string; mark: string } | null {
  switch (standing?.state) {
    case undefined:
    case "pending":
      return null;
    case "reads":
      return { title: standing.phrase, mark: STATUS_BG_CLASS[standing.status] };
    case "nothing_recorded":
      return { title: t("nav.no_data_period"), mark: "bg-muted-foreground/30" };
    case "no_data_reaches_us":
      return {
        title: t("nav.no_source_connected"),
        mark: "border border-muted-foreground/40",
      };
  }
}

function PersonSectionsNav() {
  const { t } = useTranslation();
  const { setItem } = usePortalNavActions();
  const dismiss = useDismissDrawer();
  const { item: active, person: activePerson } = useNavLocation();
  const standings = usePersonSectionStandings(activePerson);
  const standingById = new Map(standings.map((st) => [st.id as string, st]));
  const showPlanned = usePortalShowPlanned();
  const groups = visibleGroups(showPlanned);
  const glance = useSelectedPersonSection() == null;
  if (usePersonAccess(activePerson) === "deny") return null;

  return (
    <SidebarGroup>
      <PaneGroupLabel>{t("nav.groups.sections")}</PaneGroupLabel>
      <SidebarGroupContent>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton
              isActive={glance}
              onClick={() => {
                setItem(null);
                dismiss();
              }}
            >
              <LayoutGrid />
              <span>{t("nav.items.at_a_glance")}</span>
            </SidebarMenuButton>
          </SidebarMenuItem>
          {groups.map((g) => {
            const cue = sectionCue(standingById.get(g.id as string), t);
            return (
              <SidebarMenuItem key={g.id}>
                <SidebarMenuButton
                  data-planned={personSectionPlanned(g.id) || undefined}
                  isActive={active === g.id}
                  className={
                    personSectionPlanned(g.id) ? "" : undefined
                  }
                  onClick={() => {
                    setItem(g.id);
                    dismiss();
                  }}
                  title={cue?.title}
                >
                  <Layers />
                  <span className="min-w-0 flex-1 truncate">{resolveText(t, g.title)}</span>
                  {cue ? (
                    <span
                      className={cn("size-1.5 shrink-0 rounded-full", cue.mark)}
                      aria-hidden
                    />
                  ) : null}
                </SidebarMenuButton>
              </SidebarMenuItem>
            );
          })}
        </SidebarMenu>
      </SidebarGroupContent>
    </SidebarGroup>
  );
}
