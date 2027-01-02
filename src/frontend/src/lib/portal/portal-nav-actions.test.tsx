// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});
vi.mock("@/auth", () => ({ useViewer: () => ({ personId: "me-1" }) }));
vi.mock("@/queries/identity-me", () => ({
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

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

import { portalRouter } from "@/test/portal-router";

import { rememberChoice } from "./portal-choices";
import { usePortalNavActions } from "./portal-nav";

function wrapper({ children }: { children: ReactNode }) {
  return <QueryClientProvider client={new QueryClient()}>{children}</QueryClientProvider>;
}

describe("one navigation per intent", () => {
  beforeEach(() => {
    act(() => portalRouter.reset());
  });

  it("opens a direction on a lens at its own path", () => {
    const { result } = renderHook(() => usePortalNavActions(), { wrapper });

    act(() => result.current.openDirection("wiki", "Authoring"));

    expect(portalRouter.navigations).toHaveLength(1);
    expect(portalRouter.pathname).toBe("/explore/wiki/authoring");
  });

  it("closes a direction back to Explore", () => {
    act(() => portalRouter.go("/explore/dev/delivery"));
    const { result } = renderHook(() => usePortalNavActions(), { wrapper });

    act(() => result.current.openDirection(""));

    expect(portalRouter.pathname).toBe("/explore");
  });

  it.each([
    ["/home", "attention", "/home/attention"],
    ["/home/attention", null, "/home"],
    ["/explore/ai", "idle-seats", "/explore/ai/seats"],
    ["/manage/usage", "whats-new", "/manage/news"],
    ["/people/p-1", "git_output", "/people/p-1/git-output"],
    ["/people/p-1/team", "metrics", "/people/p-1/team/metrics"],
  ])("from %s, opens item %s at %s", (from, item, to) => {
    act(() => portalRouter.go(from));
    const { result } = renderHook(() => usePortalNavActions(), { wrapper });

    act(() => result.current.setItem(item));

    expect(portalRouter.pathname, `${from} + ${item}`).toBe(to);
  });

  it("opens a team view for the team that is stored at the time of the click", () => {
    act(() => portalRouter.go("/people/work-profiles"));
    const { result } = renderHook(() => usePortalNavActions(), { wrapper });

    rememberChoice("me-1", "team", "bob-1");
    act(() => result.current.setItem("metrics"));

    expect(portalRouter.pathname).toBe("/people/bob-1/team/metrics");
    window.localStorage.clear();
  });

  it("keeps the reader's place when only the page's setup changes", () => {
    const { result } = renderHook(() => usePortalNavActions(), { wrapper });

    act(() => result.current.setSlice("division"));

    expect(portalRouter.navigations.at(-1)).toMatchObject({ resetScroll: false });
  });
});
