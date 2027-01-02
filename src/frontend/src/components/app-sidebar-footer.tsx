import { Link } from "@tanstack/react-router";
import { Bug, KeyRound, Megaphone, type LucideIcon } from "lucide-react";
import { useTranslation } from "react-i18next";

import { useViewer } from "@/auth";
import { useFeedbackDialog } from "@/components/feedback-context";
import { personName } from "@/lib/identities/person-display";
import { SidebarSettings } from "@/components/sidebar-settings";
import { ThemeSwitcher } from "@/components/theme-switcher";
import { Avatar, AvatarFallback } from "@gears-frontx/ui-kit";
import {
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from "@gears-frontx/ui-kit";
import { getInitials } from "@/lib/insight/get-initials";
import { resolveZoneItem } from "@/lib/portal/nav-model";
import { linkTo } from "@/lib/portal/portal-routes";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useIcPerson } from "@/queries/ic-dashboard";
import { useIsAdmin } from "@/queries/identity-me";
import { useRelease } from "@/queries/release";

export function AppSidebarFooter({
  onNavigate,
  showFeedback = true,
}: {
  onNavigate?: () => void;
  showFeedback?: boolean;
}) {
  const { t } = useTranslation();
  const feedback = useFeedbackDialog();
  const { email: viewerEmail, personId: viewerPersonId } = useViewer();
  const viewerQ = useIcPerson(viewerPersonId ?? "");
  const viewer = viewerQ.data ?? null;
  const release = useRelease().data;
  const { isAdmin } = useIsAdmin();

  const primaryEmail = viewer?.email ?? viewerEmail;
  const primary = (viewer ? personName(viewer) : null) ?? primaryEmail;
  const showSecondary = primary !== primaryEmail;

  return (
    <>
      <SidebarMenu>
        <MenuEntry
          surface="whats-new"
          icon={Megaphone}
          label={t("whats_new.nav_label")}
          onNavigate={onNavigate}
        />
        {isAdmin ? (
          <MenuEntry
            surface="api-tokens"
            icon={KeyRound}
            label={t("nav.items.api_tokens")}
            onNavigate={onNavigate}
          />
        ) : null}
        {showFeedback && feedback ? (
          <SidebarMenuItem>
            <SidebarMenuButton
              onClick={() => {
                feedback.openFeedback();
                onNavigate?.();
              }}
            >
              <Bug />
              <span>{t("feedback.nav_label")}</span>
            </SidebarMenuButton>
          </SidebarMenuItem>
        ) : null}
      </SidebarMenu>
      <SidebarSettings />
      <ThemeSwitcher />
      {viewerEmail ? (
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton size="lg" className="cursor-default">
              <Avatar className="shrink-0">
                <AvatarFallback>{getInitials(primary) || "?"}</AvatarFallback>
              </Avatar>
              <div className="flex min-w-0 flex-1 flex-col leading-tight">
                <span className="truncate text-sm font-medium text-sidebar-foreground">
                  {primary}
                </span>
                {showSecondary ? (
                  <span className="truncate text-xs text-sidebar-foreground/60">
                    {primaryEmail}
                  </span>
                ) : null}
              </div>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
      ) : null}
      {release ? (
        <div className="flex min-w-0 flex-col px-2 text-xs leading-tight text-sidebar-foreground/60">
          <span className="truncate">{release.version}</span>
          <span className="truncate">{release.build}</span>
        </div>
      ) : null}
    </>
  );
}

function MenuEntry({
  surface,
  icon: Icon,
  label,
  onNavigate,
}: {
  surface: string;
  icon: LucideIcon;
  label: string;
  onNavigate?: () => void;
}) {
  const { zone, item: picked } = useNavLocation();
  const item = resolveZoneItem(zone, picked);

  return (
    <SidebarMenuItem>
      <SidebarMenuButton
        isActive={zone === "manage" && item === surface}
        render={
          <Link
            {...linkTo({ zone: "manage", item: surface })}
            search
            onClick={onNavigate}
          />
        }
      >
        <Icon />
        <span>{label}</span>
      </SidebarMenuButton>
    </SidebarMenuItem>
  );
}
