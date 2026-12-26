import { useQueryClient } from "@tanstack/react-query";
import { Link, useRouterState } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";

import { resolveText } from "@/i18n/localized-text";

import { visibleCatalogues } from "@/lib/custom/catalogues";
import { useDashboardBrowse } from "@/lib/custom/dashboard-browse";
import { useDashboardListSearch } from "@/lib/custom/dashboard-list-search";
import { FoldersGroup } from "@/components/portal/folder-rows";
import { CountBadge } from "@/components/portal/pane-nav";
import { PinnedGroup } from "@/components/portal/pinned-rows";
import { PaneGroupLabel } from "@/components/portal/pane-group-label";
import {
  SidebarGroup,
  SidebarGroupContent,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from "@gears-frontx/ui-kit";
import { useViewer } from "@/auth";
import { folderFromPath } from "@/lib/portal/thing-on-path";
import { knownChoicesFromCache } from "@/lib/portal/known-choices";
import { rememberChoice, storedSearchForPath } from "@/lib/portal/portal-choices";
import { usePortalSearch } from "@/lib/portal/portal-search";
import { usePortalShowPlanned } from "@/lib/portal/portal-store";
import { useIsAdmin } from "@/queries/identity-me";

const DASHBOARD_ROUTES = new Set([
  "/_shell/dashboards/",
  "/_shell/dashboards/$name",
  "/_shell/dashboards/folders/",
  "/_shell/dashboards/folders/$folder",
]);

export function CustomNav() {
  const { t } = useTranslation();
  const showPlanned = usePortalShowPlanned();
  const { isAdmin } = useIsAdmin();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const routeId = useRouterState({ select: (s) => s.matches.at(-1)?.routeId });
  const folder = folderFromPath(pathname);
  const { owned } = usePortalSearch();
  const listSearch = useDashboardListSearch();
  const { personId } = useViewer();
  const browse = useDashboardBrowse(listSearch.tag);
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
                  onClick={() => rememberChoice(personId, "owned", narrowed, "dashboards")}
                  render={
                    <Link to="/dashboards" search={{ ...listSearch, owned: narrowed }} />
                  }
                >
                  <Icon />
                  <span>{resolveText(t, label)}</span>
                </SidebarMenuButton>
                {count != null ? <CountBadge>{count}</CountBadge> : null}
              </SidebarMenuItem>
            ))}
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
  const queryClient = useQueryClient();
  const { personId } = useViewer();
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
                  render={
                    <Link
                      to={to}
                      search={storedSearchForPath(
                        to,
                        personId,
                        undefined,
                        knownChoicesFromCache(queryClient),
                      )}
                    />
                  }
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
  const listSearch = useDashboardListSearch();
  const { personId } = useViewer();
  const mine = useDashboardBrowse(listSearch.tag).find((row) => row.owned === "me");

  if (!mine) return null;

  return (
    <SidebarGroup>
      <PaneGroupLabel>{t("nav.groups.dashboards")}</PaneGroupLabel>
      <SidebarGroupContent>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton
              onClick={() => rememberChoice(personId, "owned", "me", "dashboards")}
              render={<Link to="/dashboards" search={{ ...listSearch, owned: "me" }} />}
            >
              <mine.icon />
              <span>{resolveText(t, mine.label)}</span>
            </SidebarMenuButton>
            {mine.count != null ? (
              <CountBadge>{mine.count}</CountBadge>
            ) : null}
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarGroupContent>
    </SidebarGroup>
  );
}
