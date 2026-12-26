import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import * as identityClient from "@/api/identity-client";
import { readStoredChoices, rememberChoice } from "@/lib/portal/portal-choices";

import { ANN, ANN_ROSTER, BOB, DEV, rosterOf, ZOE } from "./fixtures";
import {
  installPortalPages,
  NO_ACCESS,
  openFromMenu,
  renderAt,
  sectionPane,
  signedInAs,
  signedInWithNoReports,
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

async function waitForExplore({ router }: ReturnType<typeof renderAt>) {
  await waitFor(() => {
    expect(router.state.location.pathname.startsWith("/explore")).toBe(true);
  });
}

describe("the stored team", () => {
  it("stores the team that the reader picks in the org tree, and Explore opens on it", async () => {
    signedInAs(ANN);
    const page = renderAt(`/people/${ANN}/team`);

    await openFromMenu("People");
    const pane = await sectionPane();
    await userEvent.click(pane.getByRole("link", { name: "Bob Lead" }));
    await waitForPath(page.router, `/people/${BOB}/team`);
    expect(readStoredChoices(ANN).team).toBe(BOB);

    await openFromMenu("Explore");
    await waitForExplore(page);
    expect(page.router.state.location.search).toMatchObject({ scope: BOB });
  });

  it.each([
    ["the Work profiles list", "/people/work-profiles"],
    ["one Work profile", `/people/${DEV}/work-profile`],
  ])("opens My team on the stored team from %s", async (_page, path) => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    const { router } = renderAt(path);

    expect((await screen.findAllByText(/Dev Report/)).length).toBeGreaterThan(0);
    await userEvent.click(await screen.findByText("My team"));
    await waitForPath(router, `/people/${BOB}/team`);
  });

  it("opens My team on the own team when the stored team is not visible", async () => {
    rememberChoice(ANN, "team", ZOE);
    signedInAs(ANN);
    const { router } = renderAt("/home");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await openFromMenu("People", "My team");
    await waitForPath(router, `/people/${ANN}/team`);
  });

  it("opens Explore with no scope when the stored team is not visible", async () => {
    rememberChoice(ANN, "team", ZOE);
    signedInAs(ANN);
    const page = renderAt("/home");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await openFromMenu("Explore");
    await waitForExplore(page);
    expect(page.router.state.location.search).not.toHaveProperty("scope");
  });

  it("keeps the stored team on Explore while the roster is pending", async () => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    let release: (() => void) | undefined;
    vi.mocked(identityClient.listPeople).mockImplementation(
      () =>
        new Promise((resolve) => {
          release = () => resolve({ items: ANN_ROSTER, next_cursor: null });
        }),
    );
    const page = renderAt("/home");

    await openFromMenu("Explore");
    await waitForExplore(page);
    expect(page.router.state.location.search).toMatchObject({ scope: BOB });
    release?.();
  });

  it("restores the direct-reports choice of the stored team from the menu", async () => {
    rememberChoice(ANN, "direct", BOB);
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    const page = renderAt("/home");

    await openFromMenu("Explore");
    await waitForExplore(page);
    expect(page.router.state.location.search).toMatchObject({ scope: BOB, direct: true });
  });

  it.each([
    ["My team", "People", "My team", `/people/${ANN}/team`],
    ["Explore", "Explore", undefined, "/explore"],
    ["Reports", "Reports", undefined, "/reports"],
  ])("opens %s on the own team when the roster shows later that the stored team is not visible", async (_page, zone, item, path) => {
    rememberChoice(ANN, "team", ZOE);
    signedInAs(ANN);
    let release: (() => void) | undefined;
    vi.mocked(identityClient.listPeople).mockImplementation(
      () =>
        new Promise((resolve) => {
          release = () => resolve({ items: ANN_ROSTER, next_cursor: null });
        }),
    );
    const { router } = renderAt("/home");

    await openFromMenu(zone, item);
    await waitFor(() => {
      expect(router.state.location.href).toContain(ZOE);
    });
    release?.();
    await waitFor(() => {
      expect(router.state.location.href).not.toContain(ZOE);
    });
    expect(router.state.location.pathname.startsWith(path)).toBe(true);
    expect(screen.queryByText(NO_ACCESS)).not.toBeInTheDocument();
  });

  it("keeps the stored team for the menu when the roster read fails", async () => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    vi.mocked(identityClient.listPeople).mockRejectedValue(new Error("roster"));
    const { router } = renderAt("/home");

    await openFromMenu("People");
    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByText(NO_ACCESS)).not.toBeInTheDocument();

    signedInAs(ANN);
    await userEvent.click(screen.getByRole("button", { name: "Retry" }));
    await userEvent.click(await screen.findByText("My team"));
    await waitForPath(router, `/people/${BOB}/team`);
  });

  it.each([
    ["the own team from My team", "People", "My team", BOB, `/people/${DEV}/team`],
    ["Home from Explore", "Explore", undefined, undefined, "/home"],
    ["Home from Manage", "Manage", undefined, undefined, "/home"],
  ])("opens %s when the roster shows later that the reader has no reports", async (_page, zone, item, team, path) => {
    if (team) rememberChoice(DEV, "team", team);
    signedInWithNoReports(DEV);
    let release: (() => void) | undefined;
    vi.mocked(identityClient.listPeople).mockImplementation(
      () =>
        new Promise((resolve) => {
          release = () => resolve({ items: rosterOf(DEV), next_cursor: null });
        }),
    );
    const { router } = renderAt("/home");

    await openFromMenu(zone, item);
    await waitFor(() => {
      expect(router.state.location.pathname).not.toBe("/home");
    });
    release?.();
    await waitForPath(router, path);
    expect(screen.queryByText(NO_ACCESS)).not.toBeInTheDocument();
  });

  it("opens Home from Explore when the identity read ends after the roster and the reader has no reports", async () => {
    rememberChoice(DEV, "team", BOB);
    signedInWithNoReports(DEV);
    const me = await identityClient.getMe();
    let releaseMe: (() => void) | undefined;
    let releaseRoster: (() => void) | undefined;
    vi.mocked(identityClient.getMe).mockImplementation(
      () => new Promise((resolve) => (releaseMe = () => resolve(me))),
    );
    vi.mocked(identityClient.listPeople).mockImplementation(
      () =>
        new Promise((resolve) => {
          releaseRoster = () => resolve({ items: rosterOf(DEV), next_cursor: null });
        }),
    );
    const { router } = renderAt("/home");

    await openFromMenu("Explore");
    await waitFor(() => {
      expect(router.state.location.href).toContain(BOB);
    });
    releaseRoster?.();
    await waitFor(() => {
      expect(router.state.location.href).not.toContain(BOB);
    });
    releaseMe?.();
    await waitForPath(router, "/home");
    expect(screen.queryByText(NO_ACCESS)).not.toBeInTheDocument();
  });
});
