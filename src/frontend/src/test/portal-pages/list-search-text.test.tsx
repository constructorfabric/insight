import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { rememberVisitSearch } from "@/lib/portal/portal-choices";

import { ANN } from "./fixtures";
import {
  installPortalPages,
  openFromMenu,
  renderAt,
  sectionPane,
  signedInAs,
  waitForPath,
} from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

const ROSTER_PATH = `/people/${ANN}/team/roster`;
const ROSTER_ENTRY = "Roster · by role";

describe("the search text of a list", () => {
  it("stays on Roster after Back, the menu and the pane, but not on the next visit", async () => {
    signedInAs(ANN);
    const { router, history } = renderAt(ROSTER_PATH);
    const waitForSearchedRoster = () =>
      waitFor(() => {
        expect(router.state.location.pathname).toBe(ROSTER_PATH);
        expect(router.state.location.search).toMatchObject({ q: "Dev" });
      });

    await userEvent.type(await screen.findByPlaceholderText(/Search name/), "Dev");
    await waitForSearchedRoster();

    await openFromMenu("Home");
    await waitForPath(router, "/home");
    history.back();
    await waitForSearchedRoster();

    await openFromMenu("Home");
    await openFromMenu("People", ROSTER_ENTRY);
    await waitForSearchedRoster();

    await userEvent.click(screen.getByText("My team"));
    await waitForPath(router, `/people/${ANN}/team`);
    await userEvent.click(screen.getByText(ROSTER_ENTRY));
    await waitForSearchedRoster();

    window.sessionStorage.clear();
    await openFromMenu("Home");
    await openFromMenu("People", ROSTER_ENTRY);
    await waitForPath(router, ROSTER_PATH);
    expect(router.state.location.search).not.toHaveProperty("q");
  });

  it("adds no history entry for each letter, so one Back leaves Roster", async () => {
    signedInAs(ANN);
    const { router, history } = renderAt("/home");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await openFromMenu("People", ROSTER_ENTRY);
    await userEvent.type(await screen.findByPlaceholderText(/Search name/), "Dev R");
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ q: "Dev R" });
    });

    history.back();
    await waitFor(() => {
      expect(router.state.location.pathname).not.toBe(ROSTER_PATH);
    });
  });

  it("returns on the metrics list from the pane, with no filters of the dashboards list", async () => {
    signedInAs(ANN, { admin: true });
    rememberVisitSearch(ANN, "/dashboards/metrics", "commits");
    const { router } = renderAt("/dashboards?owned=me&tag=Ops");

    const pane = await sectionPane();
    await userEvent.click(await pane.findByRole("link", { name: "Metrics" }));
    await waitForPath(router, "/dashboards/metrics");
    expect(router.state.location.search).toMatchObject({ q: "commits" });
    expect(router.state.location.search).not.toHaveProperty("owned");
    expect(router.state.location.search).not.toHaveProperty("tag");
  });
});
