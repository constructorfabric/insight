import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import * as customClient from "@/api/custom-client";
import { rememberChoice, rememberPageChoice } from "@/lib/portal/portal-choices";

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

  it("opens a folder without the owner filter of the dashboards list", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/dashboards?owned=shared&tag=Ops");

    const pane = await sectionPane();
    await userEvent.click(await pane.findByRole("link", { name: "Platform" }));
    await waitForPath(router, `/dashboards/folders/${FOLDER}`);
    expect({ ...router.state.location.search }).toStrictEqual({ tag: ["Ops"] });
    await waitFor(() => {
      const [params] = vi.mocked(customClient.fetchDashboards).mock.lastCall ?? [];
      expect(params).toMatchObject({ folder: FOLDER });
      expect(params?.owned).toBeUndefined();
    });
  });

  it("opens a pinned dashboard with its own last range, not with the range of the open one", async () => {
    rememberPageChoice(ANN, "/dashboards/trends", "range", "P30D");
    vi.mocked(customClient.fetchPins).mockResolvedValue([
      { id: "trends", name: "Trends" },
      { id: "pulse", name: "Pulse" },
    ] as never);
    signedInAs(ANN);
    const { router } = renderAt("/dashboards/current?range=P7D");

    const pane = await sectionPane();
    await userEvent.click(await pane.findByRole("link", { name: "Trends" }));
    await waitForPath(router, "/dashboards/trends");
    expect({ ...router.state.location.search }).toStrictEqual({ range: "P30D" });

    await userEvent.click(await pane.findByRole("link", { name: "Pulse" }));
    await waitForPath(router, "/dashboards/pulse");
    expect({ ...router.state.location.search }).toStrictEqual({});
  });

  it("returns to a dashboard from the list with the range that the reader selected there", async () => {
    vi.mocked(customClient.fetchDashboards).mockResolvedValue({
      items: [{ id: "trends", name: "Trends", title: "Trends", tags: [], access: "viewer" }],
      total: 1,
    } as never);
    vi.mocked(customClient.fetchDashboardRead).mockResolvedValue({
      name: "Trends",
      body: { title: "Trends", widgets: [], time_ranges: ["P7D", "P30D"], default_range: "P7D" },
      tags: [],
      ownerPersonId: null,
      ownerName: null,
      visibility: null,
      access: "viewer",
      folders: [],
      carries: true,
    });
    signedInAs(ANN);
    const { router } = renderAt("/dashboards/trends");

    await userEvent.click(await screen.findByRole("button", { name: "Last 30 days" }));
    await waitFor(() => {
      expect({ ...router.state.location.search }).toStrictEqual({ range: "P30D" });
    });

    const pane = await sectionPane();
    await userEvent.click(await pane.findByRole("link", { name: /^All/ }));
    await waitForPath(router, "/dashboards");
    expect(router.state.location.search).not.toHaveProperty("range");
    await userEvent.click(await screen.findByRole("link", { name: "Open Trends" }));
    await waitForPath(router, "/dashboards/trends");
    expect({ ...router.state.location.search }).toStrictEqual({ range: "P30D" });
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

  it("opens the dashboards list with the stored tag from another page of the section", async () => {
    rememberChoice(ANN, "tag", JSON.stringify(["Ops"]), "dashboards");
    signedInAs(ANN, { admin: true });
    const { router } = renderAt("/dashboards/metrics");

    const pane = await sectionPane();
    await userEvent.click(await pane.findByRole("link", { name: "All dashboards" }));
    await waitForPath(router, "/dashboards");
    expect({ ...router.state.location.search }).toStrictEqual({ tag: ["Ops"] });
  });
});
