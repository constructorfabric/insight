import { renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { DashboardWidget } from "@/api/custom-client";
import { useDashboardTableUrl } from "./dashboard-table-url";

const setSearch = vi.fn();

vi.mock("@/auth", () => ({
  useViewer: () => ({ personId: "aaaaaaaa-1111-4111-8111-111111111111" }),
}));

const WIDGET: DashboardWidget = {
  id: "w1",
  name: "Authors",
  body: { type: "table", metric: "m", columns: ["author"] },
};

afterEach(() => {
  setSearch.mockReset();
  window.localStorage.clear();
  window.sessionStorage.clear();
});

describe("useDashboardTableUrl", () => {
  it("writes each table sort and search into the URL after a click", () => {
    const host = document.createElement("div");
    host.innerHTML =
      '<div data-cell-frame="card" aria-label="Authors"><input value="ada" /><table><thead><tr><th aria-sort="descending">author</th></tr></thead></table></div>';
    document.body.append(host);

    renderHook(() =>
      useDashboardTableUrl(host, [WIDGET], "/dashboards/board-1", {}, setSearch),
    );
    host.dispatchEvent(new MouseEvent("click", { bubbles: true }));

    expect(setSearch).toHaveBeenCalledWith(
      { "sort.w1": "-author", "q.w1": "ada" },
      { replace: true },
    );
    host.remove();
  });
});
