// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

const mocks = vi.hoisted(() => ({ recordUsageEvent: vi.fn() }));

vi.mock("@/queries/identity-me", () => ({
  useVisibilityPolicy: () => ({ policy: "org_chart", isFlat: false, isPending: false }),
}));
vi.mock("@/queries/visible-roster", () => ({
  useVisibleRoster: () => ({ roster: [], isPending: false, isError: false, retry: () => {} }),
}));
vi.mock("@/auth", () => ({ useViewer: () => ({ personId: "me-1" }) }));
vi.mock("@/telemetry", async () => {
  const actual = await vi.importActual<typeof import("@/telemetry")>("@/telemetry");
  return { ...actual, recordUsageEvent: mocks.recordUsageEvent };
});

import { usePickTeam, usePortalNavActions } from "./portal-nav";

function wrapper({ children }: { children: ReactNode }) {
  return <QueryClientProvider client={new QueryClient()}>{children}</QueryClientProvider>;
}

describe("filter usage", () => {
  beforeEach(() => {
    mocks.recordUsageEvent.mockClear();
  });

  it("reports the cohort a reader picked", () => {
    const { result } = renderHook(() => usePortalNavActions(), { wrapper });

    act(() => result.current.setSlice("department"));

    expect(mocks.recordUsageEvent).toHaveBeenCalledWith("cohort", "department");
  });

  it("reports that a reader narrowed a team to direct reports", () => {
    const { result } = renderHook(() => usePortalNavActions(), { wrapper });

    act(() => result.current.setDirectOnly(true));

    expect(mocks.recordUsageEvent).toHaveBeenCalledWith("scope", "subtree-direct");
  });

  it("reports that a reader picked a team, never which team", () => {
    const person = "cccccccc-1111-4111-8111-111111111111";
    const { result } = renderHook(() => usePickTeam(), { wrapper });

    act(() => result.current(person));

    expect(mocks.recordUsageEvent).toHaveBeenCalledWith("scope", "subtree");
    const reported = mocks.recordUsageEvent.mock.calls.flat().join(" ");
    expect(reported).not.toContain(person);
  });

});
