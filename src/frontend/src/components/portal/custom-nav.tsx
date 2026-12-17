import { Link, useRouterState } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";

import { resolveText } from "@/i18n/localized-text";

import { visibleCatalogues } from "@/lib/custom/catalogues";
import { useDashboardBrowse } from "@/lib/custom/dashboard-browse";
import { FoldersGroup } from "@/components/portal/folder-rows";
import { CountBadge, UnbuiltRow } from "@/components/portal/pane-nav";
import { PinnedGroup } from "@/components/portal/pinned-rows";
import { PaneGroupLabel } from "@/components/portal/pane-group-label";
import {
  SidebarGroup,
  SidebarGroupContent,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from "@gears-frontx/ui-kit";
import { dashboardBrowsePlanned, starterDashboards } from "@/lib/portal/nav-model";
import { usePortalSearch } from "@/lib/portal/portal-search";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { useIsAdmin } from "@/queries/identity-me";

const DASHBOARD_ROUTES = new Set(["/_shell/dashboards/", "/_shell/dashboards/$name"]);

export function CustomNav() {
  const { t } = useTranslation();
  const showPlanned = usePortalShowPlanned();
  const { isAdmin } = useIsAdmin();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const routeId = useRouterState({ select: (s) => s.matches.at(-1)?.routeId });
  const { folder, tag, owned } = usePortalSearch();
  const browse = useDashboardBrowse(tag);
  const onDashboards = routeId != null && DASHBOARD_ROUTES.has(routeId);

  return (
    <>
      <SidebarGroup>
        <PaneGroupLabel>{t("nav.groups.browse")}</PaneGroupLabel>
        <SidebarGroupContent>
          <SidebarMenu>
            {browse.map(({ owned: narrowed, label, icon: Icon, count }) => (
              <SidebarMenuItem key={narrowed ?? "all"}>
                <SidebarMenuButton
                  isActive={onDashboards && !folder && owned === narrowed}
                  render={
                    <Link
                      to="/dashboards"
                      search={{ owned: narrowed, tag }}
                    />
                  }
                >
                  <Icon />
                  <span>{resolveText(t, label)}</span>
                </SidebarMenuButton>
                {count != null ? <CountBadge>{count}</CountBadge> : null}
              </SidebarMenuItem>
            ))}
            {showPlanned
              ? dashboardBrowsePlanned().map((item) => (
                  <UnbuiltRow key={item.id} item={item} />
                ))
              : null}
          </SidebarMenu>
        </SidebarGroupContent>
      </SidebarGroup>
      <FoldersGroup />
      {isAdmin ? (
        <CatalogueGroup pathname={pathname} showPlanned={showPlanned} />
      ) : null}
      <PinnedGroup />
    </>
  );
}

function CatalogueGroup({
  pathname,
  showPlanned,
}: {
  pathname: string;
  showPlanned: boolean;
}) {
  const { t } = useTranslation();
  return (
    <SidebarGroup>
      <PaneGroupLabel>{t("nav.groups.catalogue")}</PaneGroupLabel>
      <SidebarGroupContent>
        <SidebarMenu>
          {visibleCatalogues(showPlanned).map(
            ({ to, label, icon: Icon, planned }) => (
              <SidebarMenuItem key={to}>
                <SidebarMenuButton
                  data-planned={planned || undefined}
                  isActive={pathname.startsWith(to)}
                  render={<Link to={to} />}
                  className={planned ? "" : undefined}
                >
                  <Icon />
                  <span>{resolveText(t, label)}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
            )
          )}
        </SidebarMenu>
      </SidebarGroupContent>
    </SidebarGroup>
  );
}

export function HomeDashboardsGroup() {
  const { t } = useTranslation();
  const showPlanned = usePortalShowPlanned();
  const mine = useDashboardBrowse().find((row) => row.owned === "me");
  const starter = showPlanned ? starterDashboards() : null;

  if (!mine && !starter) return null;

  return (
    <SidebarGroup>
      <PaneGroupLabel>{t("nav.groups.dashboards")}</PaneGroupLabel>
      <SidebarGroupContent>
        <SidebarMenu>
          {mine ? (
            <SidebarMenuItem>
              <SidebarMenuButton
                render={<Link to="/dashboards" search={{ owned: "me" }} />}
              >
                <mine.icon />
                <span>{resolveText(t, mine.label)}</span>
              </SidebarMenuButton>
              {mine.count != null ? (
                <CountBadge>{mine.count}</CountBadge>
              ) : null}
            </SidebarMenuItem>
          ) : null}
          {starter ? <UnbuiltRow item={starter} /> : null}
        </SidebarMenu>
      </SidebarGroupContent>
    </SidebarGroup>
  );
}
