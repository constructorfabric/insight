import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import * as customClient from "@/api/custom-client";
import type { Widget } from "@/api/custom-client";

import { ANN } from "./fixtures";
import { installPortalPages, renderAt, signedInAs, waitForPath } from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

beforeEach(() => {
  vi.mocked(customClient.fetchMetric).mockResolvedValue({
    name: "Lines by author",
    definition: {
      dataset: "commits",
      fields: [
        { field: "author", type: "string", as_name: "author" },
        { field: "team", type: "string", as_name: "team" },
        { field: "lines", type: "int", agg: "sum", as_name: "lines" },
      ],
      group_by: ["author", "team"],
    },
  } as never);
  vi.mocked(customClient.runMetric).mockResolvedValue({
    columns: ["author", "team", "lines"],
    rows: [
      ["grace", "alpha", 80],
      ["ada", "beta", 120],
      ["linus", "gamma", 40],
    ],
  });
  vi.mocked(customClient.fetchDependents).mockResolvedValue({ holders: [], hidden: 0 });
});

function widgetIs(widget: Partial<Widget>): void {
  vi.mocked(customClient.fetchWidget).mockResolvedValue({
    name: "Lines",
    widget: { metric: "lines", ...widget },
  } as never);
}

async function authors(): Promise<(string | null)[]> {
  await screen.findByRole("cell", { name: "grace" });
  return screen
    .getAllByRole("cell", { name: /^(ada|grace|linus)$/ })
    .map((cell) => cell.textContent);
}

describe("the sort of a result table", () => {
  it.each([
    ["a metric page", "/dashboards/metrics/lines"],
    ["a widget page", "/dashboards/widgets/lines"],
  ])("goes into the URL of %s, and a third click removes it", async (_page, path) => {
    signedInAs(ANN, { admin: true });
    widgetIs({ type: "table", columns: ["author", "team", "lines"] });
    const { router } = renderAt(path);
    expect(await authors()).toEqual(["grace", "ada", "linus"]);

    await userEvent.click(screen.getByRole("button", { name: "Order by lines" }));
    await waitFor(() => expect(router.state.location.search).toMatchObject({ sort: "lines" }));
    expect(await authors()).toEqual(["linus", "grace", "ada"]);

    await userEvent.click(screen.getByRole("button", { name: /Order by lines/ }));
    await waitFor(() => expect(router.state.location.search).toMatchObject({ sort: "-lines" }));
    expect(await authors()).toEqual(["ada", "grace", "linus"]);

    await userEvent.click(screen.getByRole("button", { name: /Order by lines/ }));
    await waitFor(() => expect(router.state.location.search).not.toHaveProperty("sort"));
    expect(await authors()).toEqual(["grace", "ada", "linus"]);
  });

  it.each([
    ["a metric page", "/dashboards/metrics/lines"],
    ["a widget page", "/dashboards/widgets/lines"],
  ])("comes from a shared link to %s", async (_page, path) => {
    signedInAs(ANN, { admin: true });
    widgetIs({ type: "table", columns: ["author", "team", "lines"] });
    renderAt(`${path}?sort=-author`);

    expect(await authors()).toEqual(["linus", "grace", "ada"]);
  });

  it("names the clicked column when the widget draws the columns in another order", async () => {
    signedInAs(ANN, { admin: true });
    widgetIs({ type: "heatmap", x: "author", y: "team", value: "lines" });
    vi.mocked(customClient.runMetric).mockResolvedValue({
      columns: ["lines", "team", "author"],
      rows: [
        [80, "alpha", "grace"],
        [120, "beta", "ada"],
        [40, "gamma", "linus"],
      ],
    });
    const { router } = renderAt("/dashboards/widgets/lines");
    await authors();

    await userEvent.click(screen.getByRole("button", { name: "Order by lines" }));
    await waitFor(() => expect(router.state.location.search).toMatchObject({ sort: "lines" }));
    expect(await authors()).toEqual(["linus", "grace", "ada"]);
  });

  it("stays on its page when the reader opens a widget that uses the metric", async () => {
    signedInAs(ANN, { admin: true });
    widgetIs({ type: "table", columns: ["author", "team", "lines"] });
    vi.mocked(customClient.fetchDependents).mockResolvedValue({
      holders: [{ kind: "widgets", id: "table", name: "Lines table" }],
      hidden: 0,
    } as never);
    const { router } = renderAt("/dashboards/metrics/lines?sort=-lines&range=P30D");

    await userEvent.click(await screen.findByRole("link", { name: "Lines table" }));
    await waitForPath(router, "/dashboards/widgets/table");
    expect({ ...router.state.location.search }).toStrictEqual({ range: "P30D" });
    expect(await authors()).toEqual(["grace", "ada", "linus"]);
  });
});
