// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});

import { pid } from "@/test/identity";
import { portalRouter } from "@/test/portal-router";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render as rtlRender, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactElement, ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { Tooltip, TooltipContent, TooltipTrigger } from "@gears-frontx/ui-kit";
import { TOOLTIP_DELAY_MS } from "@/lib/tooltip-delay";

const mocks = vi.hoisted(() => ({
  personId: null as string | null,
  isManager: true,
  isPending: false,
  topBar: null as ReactNode,
}));

vi.mock("@/auth", () => ({
  useViewer: () => ({ email: "boss@x", personId: mocks.personId }),
}));
vi.mock("@/queries/identity-me", () => ({
  useIsAdmin: () => ({ isAdmin: false, isPending: false }),
  useVisibilityPolicy: () => ({
    policy: "org_chart",
    isFlat: false,
    isPending: false,
  }),
}));
vi.mock("@/lib/portal/use-viewer-is-manager", () => ({
  useViewerIsManager: () => ({ isManager: mocks.isManager, isPending: mocks.isPending }),
}));
vi.mock("@/lib/portal/use-cohort-label", () => ({
  useCohortLabel: () => "team",
}));
vi.mock("@/queries/ic-dashboard", () => ({
  useIcPerson: () => ({ data: undefined, isPending: false, isLoading: false, isError: false, refetch: vi.fn() }),
}));
vi.mock("@/queries/visible-roster", () => ({
  useVisibleRoster: () => ({ roster: [], isPending: false, isError: false, retry: () => {} }),
}));
vi.mock("@/lib/portal/use-person-access", () => ({
  usePersonAccess: () => "allow",
}));

vi.mock("@/components/portal/domain-lens-view", () => ({
  DomainLensView: ({ config }: { config: { title: string | { key: string } } }) => (
    <div data-testid="domain-lens">
      {typeof config.title === "string" ? config.title : config.title.key}
    </div>
  ),
  Pending: ({ label }: { label: string }) => <div data-testid="pending">{label}</div>,
}));
vi.mock("@/components/portal/home-dashboards", () => ({
  HomeDashboards: () => <div data-testid="home-dashboards">Dashboards</div>,
}));
vi.mock("@/components/portal/ai-cost-view", () => ({
  AiCostView: () => <div data-testid="ai-cost" />,
}));
vi.mock("@/components/portal/manage-view", () => ({
  ManageView: () => <div data-testid="manage" />,
}));
vi.mock("@/components/portal/report-builder-view", () => ({
  ReportBuilderView: () => <div data-testid="report-builder" />,
}));
vi.mock("@/components/portal/team-state-view", () => ({
  TeamStateView: () => <div data-testid="team-state" />,
}));
vi.mock("@/components/portal/metrics-view", () => ({
  MetricsView: () => <div data-testid="metrics-view" />,
}));
vi.mock("@/components/portal/scoring-screen", () => ({
  ScoringScreen: () => <div data-testid="scoring-view" />,
}));
vi.mock("@/components/portal/employees-view", () => ({
  EmployeesView: () => <div data-testid="employees" />,
}));
vi.mock("@/components/portal/metric-groups-view", () => ({
  MetricGroupsView: ({ personId, "data-testid": testId }: { personId: string; "data-testid"?: string }) => (
    <div data-testid={testId ?? "metric-groups"}>{personId}</div>
  ),
}));
vi.mock("@/components/portal/single-group-view", () => ({
  SingleGroupView: ({ groupId, "data-testid": testId }: { groupId: string; "data-testid"?: string }) => (
    <div data-testid={testId ?? "single-group"}>{groupId}</div>
  ),
}));
vi.mock("@/components/portal/person-header", () => ({
  PersonHeader: ({ person }: { person: string }) => (
    <div data-testid="person-header">{person}</div>
  ),
}));
vi.mock("@/components/portal/lens-rail", () => ({
  LensRail: () => <div />,
  RailItems: () => <div />,
  RailFooterItems: () => <div />,
}));
vi.mock("@/components/portal/context-pane", () => ({
  ContextPane: () => <div />,
  ZonePages: () => <div />,
}));
vi.mock("@/components/portal/portal-topbar", () => ({
  PortalTopBar: () => <div>{mocks.topBar}</div>,
}));

import { usePortalScope, usePortalSlice } from "@/lib/portal/portal-nav";
import { setPortalShowPlanned } from "@/lib/portal/portal-store";
import { renderHook } from "@testing-library/react";

import { DirectionView } from "./direction-view";
import { PeopleView } from "./people-view";
import { PersonView } from "./person-view";
import { PortalLayout } from "./portal-layout";
import { SliceSelect } from "./slice-select";

function render(ui: ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return rtlRender(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

// WORKAROUND: the kit's SidebarProvider reads a media query, and jsdom has no `matchMedia`.
beforeEach(() => {
  window.matchMedia ??= ((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
  mocks.isManager = true;
  mocks.isPending = false;
  mocks.topBar = null;
  mocks.personId = pid("boss");
  act(() => {
    portalRouter.reset("/home");
    setPortalShowPlanned(true);
  });
});

describe("DirectionView", () => {
  it("routes a configured lens to DomainLensView", () => {
    render(<DirectionView dir="dev" lens="Overview" />);
    expect(screen.getByTestId("domain-lens")).toBeInTheDocument();
  });

  it("routes the Repositories lens to DomainLensView", () => {
    render(<DirectionView dir="dev" lens="Repositories" />);
    expect(screen.getByTestId("domain-lens")).toBeInTheDocument();
  });

  it("renders the roadmap note for a ComingSoon lens", () => {
    render(<DirectionView dir="dev" lens="Elements" />);
    expect(screen.getByTestId("pending").textContent).toMatch(
      /Element-level \(file\/module\) analytics/,
    );
  });

  it("names the direction in the unknown-lens note", () => {
    render(<DirectionView dir="dev" lens="Nope" />);
    expect(screen.getByTestId("pending").textContent).toMatch(
      /“Nope” isn't a metric family in Development yet/,
    );
  });

  it("asks for a direction when the pane collapsed the selection", () => {
    render(<DirectionView dir="" lens="Delivery" />);
    expect(screen.getByTestId("pending").textContent).toMatch(/Pick a direction/);
  });
});

describe("PersonView", () => {
  it("defaults to the at-a-glance dashboard with the person's header", () => {
    render(<PersonView person={pid("a")} section={null} />);
    expect(screen.getByTestId("person-header")).toHaveTextContent(pid("a"));
    expect(screen.getByTestId("page-person-at-a-glance")).toHaveTextContent(pid("a"));
    expect(screen.queryByTestId("page-person")).not.toBeInTheDocument();
  });

  it.each([
    ["task_delivery", "page-person-task-delivery"],
    ["git_output", "page-person-git-output"],
    ["collaboration", "page-person-collaboration"],
    ["ai_adoption", "page-person-ai-adoption"],
    ["wiki", "page-person-wiki"],
  ])("identifies the selected %s section", (item, testId) => {
    render(<PersonView person={pid("a")} section={item} />);
    expect(screen.getByTestId(testId)).toHaveTextContent(item);
    expect(screen.queryByTestId("page-person-at-a-glance")).not.toBeInTheDocument();
    expect(screen.queryByTestId("page-person")).not.toBeInTheDocument();
  });
});

describe("PeopleView", () => {
  it("routes items: roster (default), employees, metrics, median-by-role scaffold", () => {
    const { rerender } = render(<PeopleView item={null} />);
    expect(screen.getByTestId("team-state")).toBeInTheDocument();
    rerender(<PeopleView item="employees" />);
    expect(screen.getByTestId("employees")).toBeInTheDocument();
    rerender(<PeopleView item="metrics" />);
    expect(screen.getByTestId("metrics-view")).toBeInTheDocument();
    rerender(<PeopleView item="median-by-role" />);
    expect(screen.getByText(/Medians by role/)).toBeInTheDocument();
  });

  it("does not copy the route person into the org scope", () => {
    const scope = renderHook(() => usePortalScope());
    render(<PeopleView item={null} />);
    expect(scope.result.current.root).toBeNull();
  });
});

describe("PortalLayout zone guard", () => {
  const sentHome = () =>
    portalRouter.navigations.some((navigation) => navigation.to === "/" && navigation.replace);

  it("leaves a zone alone while the viewer's reach resolves", () => {
    mocks.isManager = false;
    mocks.isPending = true;
    act(() => portalRouter.go("/explore/dev/delivery"));
    render(<PortalLayout />);
    expect(sentHome()).toBe(false);
    expect(screen.queryByRole("status", { name: "Loading" })).toBeNull();
  });

  it("keeps an IC on Home", () => {
    mocks.isManager = false;
    render(<PortalLayout />);
    expect(sentHome()).toBe(false);
  });

  it("keeps a manager on an org zone", () => {
    act(() => portalRouter.go("/explore/dev/delivery"));
    render(<PortalLayout />);
    expect(sentHome()).toBe(false);
  });

  it.each(["/explore/dev/delivery", "/explore/ai", "/manage/usage"])(
    "tells an IC that they cannot open %s, and keeps the URL",
    (path) => {
      mocks.isManager = false;
      act(() => portalRouter.go(path));
      render(<PortalLayout />);
      expect(sentHome()).toBe(false);
      expect(portalRouter.pathname).toBe(path);
      expect(screen.getByText("You cannot open this page.")).toBeInTheDocument();
      expect(screen.queryByTestId("route-outlet")).not.toBeInTheDocument();
    },
  );

  it("keeps an IC on their own Metrics view", () => {
    mocks.isManager = false;
    mocks.personId = pid("ada");
    act(() => portalRouter.go(`/people/${pid("ada")}/team/metrics`));
    render(<PortalLayout />);
    expect(sentHome()).toBe(false);
  });

  it("shows the no-access page when an IC opens another person's Metrics view", () => {
    mocks.isManager = false;
    mocks.personId = pid("ada");
    act(() => portalRouter.go(`/people/${pid("boss")}/team/metrics`));
    render(<PortalLayout />);
    expect(sentHome()).toBe(false);
    expect(screen.getByText("You cannot open this page.")).toBeInTheDocument();
  });

  it.each(["", "/roster", "/score"])("keeps an IC on their own team page %s", (view) => {
    mocks.isManager = false;
    mocks.personId = pid("ada");
    act(() => portalRouter.go(`/people/${pid("ada")}/team${view}`));
    render(<PortalLayout />);
    expect(sentHome()).toBe(false);
  });
});

describe("PortalLayout tooltips", () => {
  it("keeps a tooltip in the content closed until the app delay passes", async () => {
    mocks.topBar = (
      <Tooltip>
        <TooltipTrigger>Help</TooltipTrigger>
        <TooltipContent>Explained</TooltipContent>
      </Tooltip>
    );
    render(<PortalLayout />);

    await userEvent.hover(screen.getByText("Help"));
    await new Promise((resolve) => setTimeout(resolve, TOOLTIP_DELAY_MS / 4));
    expect(screen.queryByText("Explained")).toBeNull();

    expect(await screen.findByText("Explained")).toBeInTheDocument();
  });
});

describe("SliceSelect", () => {
  it("shows the active dimension and writes the store on change", async () => {
    const slice = renderHook(() => usePortalSlice());
    render(<SliceSelect dims={[{ key: "division", label: "Division" }]} />);
    expect(screen.getByRole("combobox", { name: "Cohort" })).toHaveTextContent(
      "Team (all)",
    );

    await userEvent.click(screen.getByRole("combobox", { name: "Cohort" }));
    await userEvent.click(await screen.findByRole("option", { name: "Division" }));
    expect(slice.result.current).toBe("division");
  });

  it("maps the team sentinel back to an empty slice", async () => {
    act(() => portalRouter.set({ slice: "division" }));
    render(<SliceSelect dims={[{ key: "division", label: "Division" }]} />);
    const slice = renderHook(() => usePortalSlice());
    await userEvent.click(screen.getByRole("combobox", { name: "Cohort" }));
    await userEvent.click(await screen.findByRole("option", { name: "Team (all)" }));
    expect(slice.result.current).toBe("");
  });
});
