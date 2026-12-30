import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

const mocks = vi.hoisted(() => ({
  canSeeOthers: false,
  isManager: false,
  reachPending: false,
  isAdmin: false,
  showPlanned: false,
  navigate: vi.fn(),
}));

vi.mock("@tanstack/react-router", () => ({
  useNavigate: () => mocks.navigate,
  useSearch: () => ({}),
  useRouterState: ({ select }: { select: (state: { location: { pathname: string } }) => unknown }) =>
    select({ location: { pathname: "/home" } }),
}));
vi.mock("@/auth", () => ({ useViewer: () => ({ personId: "me-1" }) }));
vi.mock("@/lib/portal/use-nav-location", () => ({
  useNavLocation: () => ({ zone: "person", item: null, person: "p-1", dir: "", lens: "" }),
}));
vi.mock("@/lib/portal/use-viewer-reach", () => ({
  useViewerReach: () => ({
    canSeeOthers: mocks.canSeeOthers,
    isManager: mocks.isManager,
    isPending: mocks.reachPending,
  }),
}));
vi.mock("@/lib/portal/portal-store", () => ({
  usePortalShowPlanned: () => mocks.showPlanned,
}));
vi.mock("@/queries/identity-me", () => ({
  useIsAdmin: () => ({ isAdmin: mocks.isAdmin, isPending: false }),
  useVisibilityPolicy: () => ({ policy: "org_chart", isFlat: false, isPending: false }),
}));
vi.mock("@/queries/visible-roster", () => ({
  useVisibleRoster: () => ({
    roster: [{ person_id: "bob-1", attributes: {} }],
    isPending: false,
    isError: false,
    retry: () => {},
  }),
}));

import { forgetStoredTeam, rememberChoice } from "./portal-choices";
import { useZoneNav } from "./use-zone-nav";

function wrapper({ children }: { children: ReactNode }) {
  return <QueryClientProvider client={new QueryClient()}>{children}</QueryClientProvider>;
}

function zoneIds(): string[] {
  const { result } = renderHook(() => useZoneNav(), { wrapper });
  return result.current.zones.map((z) => z.id);
}

describe("useZoneNav", () => {
  it("keeps the people zone for a viewer with no cohort", () => {
    mocks.canSeeOthers = false;
    mocks.reachPending = false;
    mocks.isAdmin = false;

    expect(zoneIds()).toEqual(["overview", "person", "people", "reports", "custom"]);
  });

  it("opens Custom to a member who manages a cohort", () => {
    mocks.canSeeOthers = true;
    mocks.reachPending = false;
    mocks.isAdmin = false;

    expect(zoneIds()).toContain("custom");
    expect(zoneIds()).toContain("overview");
  });

  it("opens Custom to an admin who manages nobody", () => {
    mocks.canSeeOthers = false;
    mocks.reachPending = false;
    mocks.isAdmin = true;

    expect(zoneIds()).toEqual([
      "overview",
      "person",
      "people",
      "reports",
      "custom",
      "manage",
    ]);
  });

  it("offers the org zones once the viewer has a cohort", () => {
    mocks.canSeeOthers = true;

    const ids = zoneIds();

    expect(ids).toContain("overview");
    expect(ids).toContain("people");
    expect(ids).toContain("person");
  });

  it("assumes a cohort while the answer is in flight, to avoid a flash", () => {
    mocks.canSeeOthers = false;
    mocks.reachPending = true;

    expect(zoneIds()).toContain("overview");
  });

  it("offers Reports with planned sections off, now that it has a page", () => {
    mocks.canSeeOthers = true;
    mocks.reachPending = false;
    mocks.showPlanned = false;
    expect(zoneIds()).toContain("reports");
  });

  it("opens the team that is stored at the time of the click", () => {
    const { result } = renderHook(() => useZoneNav(), { wrapper });
    const people = result.current.zones.find((zone) => zone.id === "people")!;
    const openedTeam = () => mocks.navigate.mock.lastCall?.[0].params.person;

    rememberChoice("me-1", "team", "bob-1");
    result.current.selectZone(people, "employees");
    expect(openedTeam()).toBe("bob-1");

    forgetStoredTeam("me-1");
    result.current.selectZone(people, "employees");
    expect(openedTeam()).toBe("me-1");
  });

  it("opens Person on the viewer's own page, not on the person on screen", () => {
    const { result } = renderHook(() => useZoneNav(), { wrapper });
    const person = result.current.zones.find((z) => z.id === "person")!;

    result.current.selectZone(person);

    expect(mocks.navigate).toHaveBeenCalledWith(
      expect.objectContaining({
        to: "/people/$person",
        params: { person: "me-1" },
      })
    );
  });

  it.each([
    { reader: "a lead", isManager: true, pending: false, to: "/people/work-profiles" },
    { reader: "a reader whose reports still load", isManager: false, pending: true, to: "/people/work-profiles" },
    { reader: "a reader who sees others but has no reports", isManager: false, pending: false, to: "/people/$person/work-profile" },
  ])("opens Work profile at $to for $reader", ({ isManager, pending, to }) => {
    mocks.canSeeOthers = true;
    mocks.isManager = isManager;
    mocks.reachPending = pending;
    const { result } = renderHook(() => useZoneNav(), { wrapper });
    const people = result.current.zones.find((zone) => zone.id === "people")!;

    result.current.selectZone(people, "scoring");

    expect(mocks.navigate).toHaveBeenLastCalledWith(expect.objectContaining({ to }));
  });

  it("opens Manage on the admin role rather than on a cohort", () => {
    mocks.canSeeOthers = false;
    mocks.reachPending = false;
    mocks.isAdmin = true;

    const ids = zoneIds();

    expect(ids).toContain("manage");
    expect(ids).not.toContain("directions");
  });
});
