import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import * as identityClient from "@/api/identity-client";
import type { VisibilityPolicy } from "@/api/identity-client";
import * as metricResults from "@/api/metric-results-client";
import { rememberChoice } from "@/lib/portal/portal-choices";
import { setPortalShowPlanned } from "@/lib/portal/portal-store";

import { ANN, ANN_ROSTER, BOB, DEV, person, rosterOf, ZOE } from "./fixtures";
import {
  installPortalPages,
  loadedPage,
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

const ALL_BUT_WORK_PROFILES = ["roster", "employees", "metrics", "median-by-role"];

function planned(items: string[], hide: string[] = []): void {
  window.__INSIGHT_CONFIG__ = {
    nav: { planned: items.map((item) => `zone:people/item:${item}`), hide },
  };
}

afterEach(() => {
  setPortalShowPlanned(false);
  delete window.__INSIGHT_CONFIG__;
});

describe("an install that plans My team", () => {
  beforeEach(() => planned(["roster", "scoring"]));

  const LINKS: [VisibilityPolicy, string, string][] = [
    ["org_chart", `/people/${BOB}/team`, `/people/${BOB}/team/roster`],
    ["flat", "/people/team", "/people/team/roster"],
    ["flat", `/people/${ANN}/team`, "/people/team/roster"],
  ];

  it.each(LINKS)("opens Roster at its own path with the %s policy from %s", async (policy, from, to) => {
    signedInAs(ANN, { policy });
    const { router, history } = renderAt(from);

    await waitForPath(router, to);
    await loadedPage("page-people-employees");
    expect(history.length).toBe(1);
  });

  it("keeps the search text of Roster from a team link", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/team`);

    const roster = await loadedPage("page-people-employees");
    await userEvent.type(roster.getByRole("textbox"), "dev");

    expect(roster.getByRole("textbox")).toHaveValue("dev");
    expect(await roster.findByRole("link", { name: "Dev Report" })).toBeInTheDocument();
    expect(roster.queryByRole("link", { name: "Bob Lead" })).not.toBeInTheDocument();
    await vi.waitFor(() => expect(router.state.location.search).toMatchObject({ q: "dev" }));
  });

  it("keeps the period and removes the sort of My team", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/team?period=quarter&sort=name`);

    await waitForPath(router, `/people/${BOB}/team/roster`);
    expect(router.state.location.search).toEqual({ period: "quarter" });
  });

  it("opens My team while planned sections are on", async () => {
    setPortalShowPlanned(true);
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/team`);

    await loadedPage("page-people-roster");
    expect(router.state.location.pathname).toBe(`/people/${BOB}/team`);
  });

  it("opens Roster of a lead from the organization tree", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/roster`);

    const pane = await sectionPane();
    await userEvent.click(await pane.findByRole("link", { name: /Bob Lead/ }));
    await waitForPath(router, `/people/${BOB}/team/roster`);
  });
});

describe("the menu on an install that plans My team and hides Me", () => {
  beforeEach(() => planned(["roster", "scoring"], ["zone:person"]));

  it("opens Roster with the stored search text", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/roster`);
    const roster = await loadedPage("page-people-employees");
    await userEvent.type(roster.getByRole("textbox"), "dev");
    await vi.waitFor(() => expect(router.state.location.search).toMatchObject({ q: "dev" }));

    await openFromMenu("Home");
    await waitForPath(router, "/home");
    await openFromMenu("People");

    await waitForPath(router, `/people/${ANN}/team/roster`);
    expect(router.state.location.search).toMatchObject({ q: "dev" });
  });

  it("opens the own Roster when the stored team is no longer visible", async () => {
    rememberChoice(ANN, "team", ZOE);
    signedInAs(ANN);
    let loadRoster = () => {};
    vi.mocked(identityClient.listPeople).mockReturnValue(
      new Promise((resolve) => {
        loadRoster = () => resolve({ items: ANN_ROSTER, next_cursor: null });
      }),
    );
    const { router } = renderAt("/home");

    await openFromMenu("People");
    await waitForPath(router, `/people/${ZOE}/team/roster`);
    loadRoster();

    await waitForPath(router, `/people/${ANN}/team/roster`);
    expect(screen.queryByText(NO_ACCESS)).not.toBeInTheDocument();
  });
});

describe("an install that plans other team pages", () => {
  it.each([
    ["roster", "", ["employees"], "page-people-roster"],
    ["metrics", "", ["metrics"], "page-people-roster"],
    ["over-time", "", ["metrics"], "page-people-roster"],
    ["roster", "/metrics", ["roster", "employees"], "page-people-metrics"],
  ])("sends /team/%s to /team%s with %j planned", async (from, to, items, testId) => {
    planned(items);
    signedInAs(ANN);
    const { router } = renderAt(`/people/${BOB}/team/${from}`);

    await waitForPath(router, `/people/${BOB}/team${to}`);
    await loadedPage(testId);
  });
});

describe("an install where only Work profiles is ready", () => {
  beforeEach(() => planned(ALL_BUT_WORK_PROFILES));

  it.each([
    ["the own team to the list", ANN, "/people/work-profiles"],
    ["the team of another lead to the Work profile of that lead", BOB, `/people/${BOB}/work-profile`],
  ])("sends %s", async (_team, lead, to) => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${lead}/team`);

    await waitForPath(router, to);
  });

  it("does not sort the Work profiles list by the sort of My team", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team?sort=name`);

    await waitForPath(router, "/people/work-profiles");
    expect(router.state.location.search).not.toHaveProperty("sort");
  });

  it("sends a reader with no reports to the Work profile of the person that they can see", async () => {
    signedInAs(DEV, { roster: [...rosterOf(DEV), person(ZOE, "Zoe Granted")] });
    const { router } = renderAt(`/people/${ZOE}/team`);

    await waitForPath(router, `/people/${ZOE}/work-profile`);
  });

  it.each([
    ["a lead", () => signedInAs(ANN), ZOE],
    ["a reader with no reports", () => signedInWithNoReports(DEV), ANN],
  ])("shows the no-access page to %s for a person that they cannot see", async (_reader, signIn, hidden) => {
    signIn();
    const { router } = renderAt(`/people/${hidden}/team`);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/people/${hidden}/team`);
    expect(metricResults.queryMetricResults).not.toHaveBeenCalled();
  });
});

describe("an install that plans all team pages", () => {
  beforeEach(() => planned([...ALL_BUT_WORK_PROFILES, "scoring"]));

  it.each(["roster", "metrics", "over-time"])("sends /team/%s to My team", async (view) => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/${view}`);

    await waitForPath(router, `/people/${ANN}/team`);
    await loadedPage("page-people-roster");
  });

  it("keeps Direct reports only", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/roster`);

    const team = await loadedPage("page-people-roster");
    await userEvent.click(await team.findByRole("switch"));

    await vi.waitFor(() => expect(router.state.location.search).toMatchObject({ direct: true }));
    expect(screen.getByRole("switch")).toBeChecked();
  });
});
