import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import * as customClient from "@/api/custom-client";

import { ANN, FOLDER } from "./fixtures";
import { installPortalPages, renderAt, sectionPane, signedInAs, waitForPath } from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

describe("dashboard folder paths", () => {
  it("opens a folder from its path", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/dashboards/folders/${FOLDER}`);

    expect(await screen.findByRole("heading", { name: "Platform" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/dashboards/folders/${FOLDER}`);
  });

  it("keeps the search text of the dashboards list when a folder opens", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/dashboards?q=alpha");

    const pane = await sectionPane();
    await userEvent.click(await pane.findByRole("link", { name: "Platform" }));
    await waitForPath(router, `/dashboards/folders/${FOLDER}`);
    expect(router.state.location.search).toMatchObject({ q: "alpha" });
  });

  it("opens the dashboards list from the folders path with no folder", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/dashboards/folders");

    await waitForPath(router, "/dashboards");
    expect(screen.queryByText("That dashboard is not there.")).not.toBeInTheDocument();
    expect(customClient.fetchDashboardRead).not.toHaveBeenCalled();
  });

  it("does not carry the search text of the metrics list to the dashboards list", async () => {
    signedInAs(ANN, { admin: true });
    const { router } = renderAt("/dashboards/metrics?q=latency");

    const pane = await sectionPane();
    await userEvent.click(await pane.findByRole("link", { name: "Platform" }));
    await waitForPath(router, `/dashboards/folders/${FOLDER}`);
    expect(router.state.location.search).not.toHaveProperty("q");
  });
});
