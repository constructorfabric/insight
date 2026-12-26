import { useEffect, useRef, type CSSProperties, type ReactNode } from "react";
import { Navigate, Outlet, useRouterState } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";

import { useViewer } from "@/auth";
import { normalizePersonId } from "@/lib/metrics/entity";
import { ContextPane, ZonePages } from "@/components/portal/context-pane";
import {
  LensRail,
  RailFooterItems,
  RailItems,
} from "@/components/portal/lens-rail";
import { PortalTopBar } from "@/components/portal/portal-topbar";
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarInset,
  SidebarProvider,
  TooltipProvider,
  useSidebar,
} from "@gears-frontx/ui-kit";
import { useMetricsViewHidesPane } from "@/lib/portal/metrics-view-pane";
import { PortalDocumentTitle } from "@/lib/portal/document-title-frame";
import { bareLandingZone, landingDecision } from "@/lib/portal/landing-zone";
import {
  usePortalRailLabels,
  usePortalShowPlanned,
} from "@/lib/portal/portal-store";
import {
  useShellLayout,
  type ShellLayout,
} from "@/lib/portal/use-shell-layout";
import { CONTENT_ID } from "@/lib/portal/content-scroll";
import { useNavLocation } from "@/lib/portal/use-nav-location";
import { useViewerReach } from "@/lib/portal/use-viewer-reach";
import { useZoneNav } from "@/lib/portal/use-zone-nav";
import { TOOLTIP_DELAY_MS } from "@/lib/tooltip-delay";
import { LoadError } from "@/components/portal/load-error";
import { NoAccessPage } from "@/components/portal/no-access-page";
import { NoTeamAccess } from "@/components/portal/no-team-access";
import { CenteredSpinner } from "@/components/widgets/centered-spinner";
import { canSeePerson } from "@/lib/portal/page-access";
import { usePortalScope } from "@/lib/portal/portal-nav";
import { useIsAdmin } from "@/queries/identity-me";
import { useVisibleRoster } from "@/queries/visible-roster";

export function PortalLayout() {
  const paneHidden = useMetricsViewHidesPane();
  const railWidth = usePortalRailLabels() ? RAIL_WIDTH_LABELS : RAIL_WIDTH_ICONS;

  return (
    <PortalDocumentTitle>
      <SidebarProvider
        className="h-svh overflow-hidden"
        style={
          {
            "--rail-width": railWidth,
            "--sidebar-width": paneHidden
              ? railWidth
              : `calc(${railWidth} + ${PANE_WIDTH})`,
          } as CSSProperties
        }
      >
        <PaneStateForLayout />
        <ShellSidebar />
        {/* INVARIANT: `isolate` keeps the inset's stacking, sticky topbar included, under the fixed sidebar. */}
        <SidebarInset
          id={CONTENT_ID}
          data-scroll-restoration-id={CONTENT_ID}
          className="isolate min-w-0 overflow-x-clip overflow-y-auto"
        >
          {/* WORKAROUND: the kit's SidebarProvider sets a tooltip delay of 0
              for everything inside it, sidebar or not. */}
          <TooltipProvider delay={TOOLTIP_DELAY_MS}>
            <PortalTopBar />
            <ZoneGuard>
              <Outlet />
            </ZoneGuard>
          </TooltipProvider>
        </SidebarInset>
      </SidebarProvider>
    </PortalDocumentTitle>
  );
}

const RAIL_WIDTH_ICONS = "calc(var(--sidebar-width-icon) + 1px)";
const RAIL_WIDTH_LABELS = "12rem";
const PANE_WIDTH = "16rem";

export function ShellSidebar() {
  const { isMobile } = useSidebar();

  return (
    <Sidebar
      collapsible="icon"
      className={
        // WORKAROUND: the kit's phone drawer is a Sheet, whose 24px inset pads
        // the sidebar inside it; the sidebar's rows carry their own spacing.
        "md:overflow-hidden md:*:flex-row [--sheet-inset:0]"
      }
    >
      {isMobile ? (
        <PhoneDrawer />
      ) : (
        <>
          <LensRail />
          <ContextPane />
        </>
      )}
    </Sidebar>
  );
}

function PhoneDrawer() {
  const { t } = useTranslation();
  const nav = useZoneNav();

  return (
    <>
      <SidebarContent>
        <RailItems />
        <div
          role="navigation"
          aria-label={t("common.a11y.section_navigation")}
          className="contents"
        >
          <ZonePages nav={nav} />
        </div>
      </SidebarContent>
      <SidebarFooter>
        <RailFooterItems />
      </SidebarFooter>
    </>
  );
}

// WORKAROUND: the kit's `open` defaults to true and survives a resize, and its `setOpen`
// changes on every toggle, so the pane state resets only when the layout changes.
function PaneStateForLayout() {
  const layout = useShellLayout();
  const { setOpen } = useSidebar();
  const previous = useRef<ShellLayout | null>(null);
  useEffect(() => {
    if (previous.current === layout) return;
    previous.current = layout;
    setOpen(layout === "wide");
  }, [layout, setOpen]);
  return null;
}

const TEAM_SCOPED_ZONES: ReadonlySet<string> = new Set(["directions", "aicost", "reports"]);

function ZoneGuard({ children }: { children: ReactNode }) {
  const { zone, person } = useNavLocation();
  const { personId } = useViewer();
  const { canSeeOthers, isPending, isError, retry } = useViewerReach();
  const fromMenu = useRouterState({ select: (state) => state.location.state.fromMenu });
  const ownPage = person !== "" && person === normalizePersonId(personId ?? "");
  const { isAdmin, isPending: adminPending, isError: adminError } = useIsAdmin();
  const adminUnknown = adminPending || adminError;
  const homeShown = bareLandingZone(usePortalShowPlanned()) === "overview";
  const decision = landingDecision({
    zone,
    mgrPending: isPending || isError,
    canSeeOthers,
    adminPending: adminUnknown,
    isAdmin,
    homeShown,
    ownPage: zone === "people" && ownPage,
  });

  if (isError && !canSeeOthers && TEAM_SCOPED_ZONES.has(zone)) return <LoadError onRetry={retry} />;
  if (decision.kind === "reset") {
    if (fromMenu && zone === "people") return <NoTeamAccess />;
    if (fromMenu || zone === "overview") return <Navigate to="/" search replace />;
    return <NoAccessPage />;
  }
  return <ScopedTeamGuard>{children}</ScopedTeamGuard>;
}

function ScopedTeamGuard({ children }: { children: ReactNode }) {
  const { zone } = useNavLocation();
  const { personId } = useViewer();
  const scope = usePortalScope();
  const scoped = TEAM_SCOPED_ZONES.has(zone);
  const roster = useVisibleRoster(scoped && Boolean(scope.root));

  if (!scoped || !scope.root) return children;
  if (!personId || roster.isPending) return <CenteredSpinner className="min-h-40" />;
  if (roster.isError) return <LoadError onRetry={roster.retry} />;
  const visible = roster.roster.map((person) => person.person_id);
  if (!canSeePerson(personId, scope.root, visible)) return <NoTeamAccess />;
  return children;
}
