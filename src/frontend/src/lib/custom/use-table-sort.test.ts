vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock } = await import("@/test/portal-router");
  return portalRouterMock();
});
vi.mock("@/auth", () => ({ useViewer: () => ({ personId: ANN }) }));

import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { readStoredChoices } from "@/lib/portal/portal-choices";
import { portalRouter } from "@/test/portal-router";

import { useTableSort } from "./use-table-sort";

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";

beforeEach(() => {
  portalRouter.reset("/dashboards/metrics/lines");
  window.localStorage.clear();
});

describe("useTableSort", () => {
  it("reads the sort from the URL and stores it when the reader changes it", () => {
    portalRouter.set({ sort: "-lines" });
    const { result } = renderHook(() => useTableSort());
    expect(result.current.sort).toBe("-lines");
    expect(readStoredChoices(ANN).pages).toBeUndefined();

    act(() => result.current.onSort("author"));

    expect(portalRouter.search.sort).toBe("author");
    expect(readStoredChoices(ANN).pages?.["/dashboards/metrics/lines"]?.sort).toBe("author");
  });
});
