import { Link, useRouterState } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { Pin } from "lucide-react";

import type { Listed } from "@/api/custom-client";
import { PaneGroupLabel } from "@/components/portal/pane-group-label";
import {
  SidebarGroup,
  SidebarGroupContent,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from "@gears-frontx/ui-kit";
import { dashboardIdFromPath } from "@/lib/custom/dashboard-path";
import { dashboardQuery, pinsQuery } from "@/queries/custom";

export function PinnedGroup() {
  const { t } = useTranslation();
  const { data: pins } = useQuery(pinsQuery());
  const open = useRouterState({
    select: (s) => dashboardIdFromPath(s.location.pathname),
  });

  if (!pins || pins.length === 0) return null;

  return (
    <SidebarGroup>
      <PaneGroupLabel>{t("nav.groups.pinned")}</PaneGroupLabel>
      <SidebarGroupContent>
        <SidebarMenu>
          {pins.map((pin) => (
            <PinnedRow key={pin.id} pin={pin} active={pin.id === open} />
          ))}
        </SidebarMenu>
      </SidebarGroupContent>
    </SidebarGroup>
  );
}

function PinnedRow({ pin, active }: { pin: Listed; active: boolean }) {
  const { data } = useQuery(dashboardQuery(pin.id));

  return (
    <SidebarMenuItem>
      <SidebarMenuButton
        isActive={active}
        render={<Link to="/dashboards/$name" params={{ name: pin.id }} search />}
      >
        <Pin />
        <span>{data?.title || pin.name}</span>
      </SidebarMenuButton>
    </SidebarMenuItem>
  );
}
